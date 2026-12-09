import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { open } from '@tauri-apps/plugin-dialog'
import { SignalTree } from './components/SignalTree'
import { Dialog, DifferenceDialog, Inspector } from './components/Inspector'
import { AXIS_RIGHT, AXIS_WIDTH, DigitalLanes, Plot } from './components/Plot'
import { cursorData, useCursors, useWindow, windowData } from './ipc'
import { useMeasure } from './measure'
import { displayTraces, useSession } from './session'
import type { Tool } from './session'
import { seconds } from './types'
import type { Dataset, DisplayTrace, Range } from './types'

const toolOptions: { id: Tool; label: string; description: string }[] = [
  { id: 'X', label: 'X', description: '框选 X 轴' },
  { id: 'Y', label: 'Y', description: '框选 Y 轴' },
  { id: 'XY', label: 'XY', description: '框选 X / Y 轴' },
  { id: 'Pan', label: '平移', description: '拖动平移时间轴' },
]
const EMPTY_TRACES: DisplayTrace[] = []

export default function App() {
  const datasets = useSession(s => s.datasets)
  const selected = useSession(s => s.selected)
  const differences = useSession(s => s.differences)
  const panes = useSession(s => s.panes)
  const range = useSession(s => s.range)
  const times = useSession(s => s.times)
  const tool = useSession(s => s.tool)
  const active = useSession(s => s.active)
  const [busy, setBusy] = useState(false)
  const running = useRef(false)
  const [error, setError] = useState('')
  const [status, setStatus] = useState('')
  const [drop, setDrop] = useState<string[] | null>(null)
  const [over, setOver] = useState(false)
  const [differenceForm, setDifferenceForm] = useState(false)
  const work = useRef<HTMLElement>(null)
  const width = Math.max(0, Math.min(8192, useMeasure(work).width - AXIS_WIDTH - AXIS_RIGHT - 30))
  const traces = useMemo(() => displayTraces(datasets, selected, differences), [datasets, selected, differences])
  const normal = useMemo(() => traces.filter(trace => trace.request.kind === 'signal'), [traces])
  const compared = useMemo(() => traces.filter(trace => trace.request.kind === 'difference'), [traces])
  const analog = useMemo(() => {
    const groups = new Map<number, DisplayTrace[]>()
    for (const trace of traces.filter(trace => trace.kind === 'Analog')) {
      const group = groups.get(trace.pane) ?? []
      group.push(trace)
      groups.set(trace.pane, group)
    }
    return groups
  }, [traces])
  const digital = useMemo(() => traces.filter(trace => trace.kind !== 'Analog'), [traces])
  const folds = useMemo(() => datasets.flatMap(dataset =>
    dataset.steady ? [[dataset.steady[1] + dataset.offset, dataset.steady[2] + dataset.offset] as Range] : []), [datasets])
  const request = useCallback(() => windowData(normal, range, width), [normal, range, width])
  const compare = useCallback(() => windowData(compared, range, width), [compared, range, width])
  const read = useCallback(() => cursorData(traces, [times.A, times.B]), [traces, times])
  const data = useWindow(request, setError)
  const comparison = useWindow(compare, setError, true)
  const cursors = useCursors(read, setError)
  const waves = useMemo(() => new Map([...data, ...comparison]), [data, comparison])

  const importPaths = useCallback(async (paths: string[], append: boolean) => {
    if (!paths.length || running.current) return
    running.current = true
    setBusy(true)
    setError('')
    setStatus('正在加载、校验并建立索引…')
    try {
      const result = await invoke<Dataset[]>('import_files', { paths, append })
      useSession.getState().importDatasets(result, !append)
      setStatus('')
    } catch (reason) {
      setError(String(reason))
      setStatus('')
    } finally {
      running.current = false
      setBusy(false)
    }
  }, [])

  const picker = useCallback(async (append: boolean) => {
    try {
      const paths = await open({ multiple: true, directory: false, filters: [{ name: '波形文件', extensions: ['pevt', 'csv'] }] })
      if (paths?.length) await importPaths(paths, append)
    } catch (reason) { setError(String(reason)) }
  }, [importPaths])

  const remove = useCallback(async (id: number) => {
    try { useSession.getState().refresh(await invoke<Dataset[]>('remove_dataset', { id })) }
    catch (reason) { setError(String(reason)) }
  }, [])
  const offset = useCallback(async (id: number, offset: number) => {
    try { useSession.getState().refresh(await invoke<Dataset[]>('time_offset', { id, offset })) }
    catch (reason) { setError(String(reason)) }
  }, [])
  const watch = useCallback(async (id: number, enabled: boolean) => {
    try {
      await invoke('auto_reload', { id, enabled })
      useSession.getState().watch(id, enabled)
    } catch (reason) { setError(String(reason)) }
  }, [])

  useEffect(() => {
    // Ordinary browser previews can render the empty state. Native file
    // operations and waveforms are available from the desktop app.
    if (!('__TAURI_INTERNALS__' in window)) return
    const pending: string[] = []
    const accept = async () => {
      const paths = await invoke<string[]>('incoming')
      if (!paths.length) return
      if (running.current) { pending.push(...paths); return }
      await importPaths(paths, useSession.getState().datasets.length > 0)
      if (pending.length) await importPaths(pending.splice(0), true)
    }
    const handlers = [
      listen('files-incoming', () => { void accept().catch(reason => setError(String(reason))) }),
      listen<{ id: number; revision: number }>('dataset-reloaded', async event => {
        try {
          const catalog = await invoke<Dataset[]>('dataset_list')
          useSession.getState().refresh(catalog, true)
          setStatus(`[DS-${event.payload.id}] 已重载 · 版本 ${event.payload.revision}`)
        } catch (reason) { setError(String(reason)) }
      }),
      listen<string>('reload-error', event => setError(event.payload)),
      getCurrentWindow().onDragDropEvent(event => {
        if (event.payload.type === 'drop') { setOver(false); setDrop(event.payload.paths) }
        else if (event.payload.type === 'enter') setOver(true)
        else if (event.payload.type === 'leave') setOver(false)
      }),
    ]
    Promise.all(handlers).then(accept).catch(reason => setError(String(reason)))
    return () => { handlers.forEach(handler => void handler.then(unlisten => unlisten()).catch(() => {})) }
  }, [importPaths])

  useEffect(() => {
    function shortcuts(event: KeyboardEvent) {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'o') {
        event.preventDefault()
        if (!running.current) void picker(event.shiftKey)
      }
      if (!event.metaKey && !event.ctrlKey && event.key.toLowerCase() === 'f' &&
        !(event.target instanceof HTMLElement && ['INPUT', 'SELECT', 'TEXTAREA'].includes(event.target.tagName))) useSession.getState().fit()
    }
    window.addEventListener('keydown', shortcuts)
    return () => window.removeEventListener('keydown', shortcuts)
  }, [picker])

  const applyDrop = (append: boolean) => {
    if (drop) void importPaths(drop, append)
    setDrop(null)
  }
  const foldCount = folds.length
  const hasData = datasets.length > 0

  return <div className="application">
    <header className="topbar">
      <div className="brand"><span aria-hidden="true" className="brand-mark">∿</span><div><strong>PULSE</strong><span>Viewer</span></div></div>
      <div className="toolbar-group files">
        <button className="primary" title="打开文件并替换当前会话（Ctrl/⌘ + O）" onClick={() => void picker(false)} disabled={busy}>打开文件</button>
        <button title="保留已加载的数据集（Ctrl/⌘ + Shift + O）" onClick={() => void picker(true)} disabled={busy}>＋ 追加导入</button>
      </div>
      <div className="toolbar-group modes" aria-label="波形工具">
        {toolOptions.map(option => <button key={option.id} title={option.description}
          aria-label={option.description} aria-pressed={tool === option.id} onClick={() => useSession.getState().setTool(option.id)}>{option.label}</button>)}
      </div>
      <div className="toolbar-group view-actions">
        <button disabled={!hasData} onClick={() => useSession.getState().fit()} title="恢复全数据时域和自动 Y 轴（F）">适应全部</button>
        <button disabled={!hasData} onClick={() => useSession.getState().addPane()}>＋ Pane</button>
      </div>
      <span className="toolbar-sources">{hasData ? `${datasets.length} 数据源` : '未加载文件'}</span>
    </header>
    {error ? <div className="banner error" role="alert"><span>{error}</span><button aria-label="关闭错误" className="icon-button" onClick={() => setError('')}>×</button></div> : null}
    {busy ? <div className="banner loading" role="status"><span className="spinner" />{status}</div> : null}
    <div className="main-layout">
      <SignalTree disabled={busy} onRemove={remove} onOffset={offset} onWatch={watch} />
      <main className="workbench" ref={work} aria-label="波形工作区">
        {hasData ? <>
          <div className="workspace-heading"><h1>波形工作区</h1><span>{seconds(range[0])} → {seconds(range[1])}</span></div>
          <div className="pane-stack">
            {panes.map(pane => <Plot key={pane.id} pane={pane} active={active === pane.id} removable={panes.length > 1}
              traces={analog.get(pane.id) ?? EMPTY_TRACES} folds={folds} waves={waves} />)}
            <DigitalLanes traces={digital} folds={folds} waves={data} />
          </div>
        </> : <div className="welcome">
          <div className="welcome-icon" aria-hidden="true"><span>∿</span><i /></div>
          <h1>打开波形文件</h1>
          <p>拖入 PULSE 事件流或 PLECS CSV。追加数据集后，可在同一 Pane 对照波形。</p>
          <button className="primary" onClick={() => void picker(false)} disabled={busy}>选择文件</button>
          <small>.pevt · .csv</small>
        </div>}
      </main>
      <Inspector traces={traces} cursors={cursors} differences={comparison} makeDifference={() => setDifferenceForm(true)} />
    </div>
    <footer className="statusbar">
      <span><i className={`health-dot ${hasData ? '' : 'idle'}`} />{busy ? '正在导入' : status || (hasData ? `${traces.length} 个已选通道` : '等待导入')}</span>
      {foldCount ? <span className="fold-status">▧ 稳态折叠展开 · {foldCount} 数据集</span> : null}
      <span className="status-tip">{hasData ? '滚轮缩放 · Shift + 滚轮缩放 Y · 拖动 A/B 调整游标' : 'PULSEES1 / PLECS CSV'}</span>
    </footer>
    {over ? <div className="drag-target" aria-hidden="true">拖放波形文件</div> : null}
    {drop ? <Dialog title="导入拖放文件" close={() => setDrop(null)}>
      <div className="dialog-form"><p>{drop.length} 个文件</p>
        <div className="dialog-actions"><button onClick={() => setDrop(null)}>取消</button>
          <button disabled={busy} onClick={() => applyDrop(false)}>打开并替换</button>
          <button className="primary" disabled={busy} onClick={() => applyDrop(true)}>追加导入</button></div></div>
    </Dialog> : null}
    {differenceForm ? <DifferenceDialog close={() => setDifferenceForm(false)} /> : null}
  </div>
}
