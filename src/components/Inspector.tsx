import { useMemo, useState } from 'react'
import { channelMap, useSession, useTraceStyles } from '../session'
import type { Cursor } from '../session'
import { fullLabel, number, seconds, sourceLabel } from '../types'
import type { Dataset, DisplayTrace, Range, Wave } from '../types'
import { TraceStyleButton } from './TraceStyleButton'

export function DifferenceDialog({ close }: { close: () => void }) {
  const datasets = useSession(s => s.datasets)
  const panes = useSession(s => s.panes)
  const chosen = useSession(s => s.selected)
  const traces = useMemo(() => [...channelMap(datasets)].filter(([, ref]) => ref.signal.kind === 'Analog'), [datasets])
  const [a, setA] = useState(traces.find(([key]) => chosen[key] !== undefined)?.[0] ?? traces[0]?.[0] ?? '')
  const from = traces.find(([key]) => key === a)?.[1]
  const right = traces.filter(([, ref]) => ref.dataset.id !== from?.dataset.id)
  const [b, setB] = useState('')
  const bKey = right.some(([key]) => key === b) ? b : right.find(([, ref]) => ref.signal.original === from?.signal.original)?.[0] ?? right[0]?.[0] ?? ''
  const [pane, setPane] = useState('new')
  type Entry = typeof traces[number]
  const option = ([key, { dataset, signal }]: Entry) =>
    <option value={key} key={key}>[{sourceLabel(dataset.id)}] {fullLabel(signal)} {signal.unit}</option>
  return <Dialog title="创建差值通道" close={close}>
    <form className="dialog-form" onSubmit={event => {
      event.preventDefault()
      if (!a || !bKey) return
      const state = useSession.getState()
      const target = pane === 'new' ? state.addPane('差值波形') : Number(pane)
      state.addDifference(a, bKey, target)
      close()
    }}>
      <label>通道 A<select autoFocus value={a} onChange={event => { setA(event.target.value); setB('') }}>{traces.map(option)}</select></label>
      <label>通道 B<select value={bKey} onChange={event => setB(event.target.value)}>{right.map(option)}</select></label>
      <label>显示在<select value={pane} onChange={event => setPane(event.target.value)}>
        <option value="new">新建差值 Pane</option>{panes.map(p => <option key={p.id} value={p.id}>{p.title}</option>)}
      </select></label>
      <div className="dialog-actions"><button type="button" onClick={close}>取消</button>
        <button className="primary" disabled={!a || !bKey}>创建 A − B</button></div>
    </form>
  </Dialog>
}

export function Dialog({ title, close, children }: { title: string; close: () => void; children: React.ReactNode }) {
  return <div className="dialog-backdrop" onMouseDown={event => { if (event.target === event.currentTarget) close() }}>
    <section className="dialog" role="dialog" aria-modal="true" aria-label={title}
      onKeyDown={event => { if (event.key === 'Escape') close() }}>
      <header><h2>{title}</h2><button className="icon-button" onClick={close} aria-label="关闭">×</button></header>
      {children}
    </section>
  </div>
}

function CursorField({ cursor }: { cursor: Cursor }) {
  const time = useSession(s => s.times[cursor])
  const active = useSession(s => s.cursor)
  const [draft, setDraft] = useState<string | null>(null)
  function commit() {
    if (draft !== null && draft.trim() && Number.isFinite(Number(draft))) useSession.getState().setTime(cursor, Number(draft))
    setDraft(null)
  }
  return <div className="cursor-field">
    <button className={`cursor-chip chip-${cursor}`} aria-label={`选中游标 ${cursor}`} aria-pressed={active === cursor}
      onClick={() => useSession.getState().setCursor(cursor)}>{cursor}</button>
    <input aria-label={`游标 ${cursor} 秒`} value={draft ?? String(Number(time.toPrecision(16)))} title="按 Enter 应用秒值"
      onChange={event => setDraft(event.target.value)} onBlur={commit}
      onKeyDown={event => {
        if (event.key === 'Enter') { commit(); event.currentTarget.select() }
        if (event.key === 'Escape') setDraft(null)
      }} />
    <span>s</span>
  </div>
}

function Metadata({ dataset }: { dataset: Dataset }) {
  const [expanded, setExpanded] = useState(false)
  return <div className="health-entry">
    <div className="health-head"><span className={`health-dot ${dataset.diagnostic || !['READY', 'COMPLETED'].includes(dataset.status) ? 'warn' : ''}`} />
      <strong>[{sourceLabel(dataset.id)}]</strong><button className="text-button" onClick={() => setExpanded(!expanded)}
        aria-expanded={expanded}>{expanded ? '收起详情' : '元数据'}</button></div>
    <p><code>{dataset.status}</code><span>{dataset.records.toLocaleString()} {dataset.source === 'CSV' ? '采样点' : '事件'}</span></p>
    {dataset.steady ? <p className="fold-status">稳态展开 {seconds(dataset.steady[1] + dataset.offset)} → {seconds(dataset.steady[2] + dataset.offset)}</p> : null}
    {dataset.diagnostic ? <p className="health-message">{dataset.diagnostic}</p> : null}
    {expanded ? <div className="metadata">
      {dataset.modes !== null ? <p>{dataset.modes} 模态 · {dataset.dimension} 维状态 · {dataset.digitalRecords.toLocaleString()} 数字记录</p> : null}
      <ul>{dataset.paths.map(path => <li key={path} title={path}>{path}</li>)}</ul>
      {dataset.metadata ? <pre>{JSON.stringify(dataset.metadata, null, 2)}</pre> : null}
    </div> : null}
  </div>
}

function CursorChannel({ trace }: { trace: DisplayTrace }) {
  const color = useTraceStyles(state => state.styles[trace.styleKey]?.color ?? trace.color)
  return <th title={`[${trace.source}] ${trace.label}${trace.unit ? ` (${trace.unit})` : ''}`}>
    <span style={{ color }}>{trace.label}</span><small>[{trace.source}]</small>
  </th>
}

interface InspectorProps {
  traces: DisplayTrace[]
  cursors: Map<string, Range>
  differences: Map<string, Wave>
  makeDifference: () => void
}

export function Inspector({ traces, cursors, differences, makeDifference }: InspectorProps) {
  const datasets = useSession(s => s.datasets)
  const panes = useSession(s => s.panes)
  const times = useSession(s => s.times)
  const dt = times.B - times.A
  const recipes = traces.filter(trace => trace.request.kind === 'difference')
  return <aside className="inspector" aria-label="测量与对照">
    <div className="inspector-top"><h2>测量与对照</h2></div>
    <section className="inspect-block">
      <h3>双游标 <span>A / B</span></h3>
      <CursorField cursor="A" /><CursorField cursor="B" />
      <div className="metrics"><div><span>Δt</span><strong>{seconds(dt)}</strong></div>
        <div><span>1 / Δt</span><strong>{dt === 0 ? '—' : `${number(1 / dt)} Hz`}</strong></div></div>
      {traces.length ? <div className="cursor-table">
        <table><thead><tr><th>通道</th><th>A</th><th>B</th><th>Δy</th></tr></thead>
          <tbody>{traces.map(trace => {
            const [a, b] = cursors.get(trace.key) ?? []
            return <tr key={trace.key}>
              <CursorChannel trace={trace} />
              <td>{number(a, 5)}</td><td>{number(b, 5)}</td><td>{number(a === undefined || b === undefined ? undefined : b - a, 5)}</td>
            </tr>
          })}</tbody>
        </table>
      </div> : null}
    </section>
    <section className="inspect-block difference-block">
      <h3>差值通道<button className="text-button add-difference" onClick={makeDifference}
        disabled={datasets.filter(dataset => dataset.signals.some(s => s.kind === 'Analog')).length < 2}>＋ 创建差值</button></h3>
      {recipes.map(trace => {
        const wave = differences.get(trace.key)
        return <article key={trace.key} className="difference-card">
          <div className="recipe-head"><div className="recipe-title">
            <TraceStyleButton styleKey={trace.styleKey} defaultColor={trace.color} label={`[${trace.source}] ${trace.label}`} />
            <div><strong>{trace.label}</strong><code>[{trace.source}]</code></div>
          </div>
            <button className="icon-button" aria-label={`移除差值 ${trace.label}`} onClick={() => useSession.getState().removeDifference(trace.key)}>×</button></div>
          <div className="metrics"><div><span>RMS</span><strong>{number(wave?.rms)} {trace.unit}</strong></div>
            <div><span>最大绝对值</span><strong>{number(wave?.max)} {trace.unit}</strong></div></div>
          <div className="recipe-foot"><span>{wave === undefined ? '计算中…' : `${wave.count.toLocaleString()} 点`}</span>
            <select value={trace.pane} aria-label="差值 Pane" onChange={event => useSession.getState().choose(trace.key, Number(event.target.value), true)}>
              {panes.map(pane => <option value={pane.id} key={pane.id}>{pane.title}</option>)}</select>
          </div>
        </article>
      })}
      {recipes.length === 0 ? <p className="small-empty">选择不同数据集的两个模拟通道，查看当前视窗内的 A − B。</p> : null}
    </section>
    <section className="inspect-block">
      <h3>数据健康</h3>
      {datasets.map(dataset => <Metadata dataset={dataset} key={dataset.id} />)}
      {datasets.length === 0 ? <p className="small-empty">暂无数据集</p> : null}
    </section>
  </aside>
}
