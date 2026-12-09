import { memo, useMemo, useState } from 'react'
import { matched, useSession } from '../session'
import type { Pane } from '../session'
import { fullLabel, signalKey, signalStyleKey, sourceLabel, traceColor } from '../types'
import type { Dataset, Signal } from '../types'
import { TraceStyleButton } from './TraceStyleButton'

const scale = { s: 1, 'μs': 1e-6, ns: 1e-9 } as const
type OffsetUnit = keyof typeof scale

const SignalRow = memo(function SignalRow({ dataset, signal, pane, panes, active }: {
  dataset: Dataset; signal: Signal; pane?: number; panes: Pane[]; active: number
}) {
  const key = signalKey(dataset, signal)
  const display = signal.kind === 'Analog' ? signal.unit : signal.kind.toUpperCase()
  const label = fullLabel(signal)
  return <div className={`signal-row ${pane !== undefined ? 'checked' : ''}`}>
    <label title={`[${sourceLabel(dataset.id)}] ${label}`}>
      <input type="checkbox" aria-label={`[${sourceLabel(dataset.id)}] ${label}`} checked={pane !== undefined}
        onChange={event => useSession.getState().choose(key, active, event.target.checked)} />
      <span className="signal-name">{signal.original}{signal.name !== signal.original ? <small>{signal.name}</small> : null}</span>
      <code className="signal-unit">{display}</code>
    </label>
    <TraceStyleButton styleKey={signalStyleKey(dataset, signal)} defaultColor={traceColor(signal.original, dataset.id)}
      label={`[${sourceLabel(dataset.id)}] ${label}`} />
    {pane !== undefined && signal.kind === 'Analog' && panes.length > 1 ? <select value={pane} aria-label={`[${sourceLabel(dataset.id)}] ${label} Pane`}
      onChange={event => useSession.getState().choose(key, Number(event.target.value), true)}>
      {panes.map(p => <option value={p.id} key={p.id}>{p.title}</option>)}
    </select> : null}
  </div>
})

function OffsetControl({ dataset, setOffset, disabled }: { dataset: Dataset; setOffset: (id: number, value: number) => void; disabled: boolean }) {
  const [unit, setUnit] = useState<OffsetUnit>('μs')
  const [draft, setDraft] = useState<string | null>(null)
  return <form className="offset" onSubmit={event => {
    event.preventDefault()
    if (draft === null) return
    const value = Number(draft)
    if (Number.isFinite(value)) setOffset(dataset.id, value * scale[unit])
    setDraft(null)
  }}>
    <label htmlFor={`offset-${dataset.id}`}>Δt</label>
    <input id={`offset-${dataset.id}`} step="any" type="number" aria-label={`[${sourceLabel(dataset.id)}] 时间偏移`}
      value={draft ?? Number((dataset.offset / scale[unit]).toPrecision(12))}
      onChange={event => setDraft(event.target.value)} />
    <select aria-label="偏移单位" value={unit} onChange={event => {
      setDraft(null)
      setUnit(event.target.value as OffsetUnit)
    }}>{(Object.keys(scale) as OffsetUnit[]).map(value => <option key={value}>{value}</option>)}</select>
    <button className="text-button" disabled={disabled || draft === null}>应用</button>
  </form>
}

interface TreeProps {
  disabled: boolean
  onRemove: (id: number) => void
  onOffset: (id: number, value: number) => void
  onWatch: (id: number, enabled: boolean) => void
}

export const SignalTree = memo(function SignalTree({ disabled, onRemove, onOffset, onWatch }: TreeProps) {
  const datasets = useSession(s => s.datasets)
  const selected = useSession(s => s.selected)
  const panes = useSession(s => s.panes)
  const active = useSession(s => s.active)
  const watched = useSession(s => s.watched)
  const [query, setQuery] = useState('')
  const matches = useMemo(() => new Map(datasets.map(d => [d.id, matched(datasets, d.id).length])), [datasets])
  const filter = query.trim().toLowerCase()
  return <aside className="sidebar" aria-label="信号树">
    <div className="sidebar-heading">
      <div className="heading-row"><h2>信号源</h2><span>{datasets.length} 个数据集</span></div>
      <div className="search"><span aria-hidden="true">⌕</span><input type="search" placeholder="搜索通道、元件或单位" aria-label="搜索通道、元件或单位"
        value={query} onChange={event => setQuery(event.target.value)} /></div>
    </div>
    <div className="tree-scroll">
      {datasets.map(dataset => {
        const signals = dataset.signals.filter(signal => !filter || `${signal.original} ${signal.name} ${signal.unit} ${signal.kind}`.toLowerCase().includes(filter))
        const analog = signals.filter(s => s.kind === 'Analog')
        const digital = signals.filter(s => s.kind !== 'Analog')
        const count = matches.get(dataset.id) ?? 0
        const rows = (signals: Signal[]) => signals.map(signal => <SignalRow key={signal.id} dataset={dataset} signal={signal}
          pane={selected[signalKey(dataset, signal)]} active={active} panes={panes} />)
        return <section className="dataset-card" key={dataset.id}>
          <details open>
            <summary>
              <span className="dataset-label">{sourceLabel(dataset.id)}</span>
              <span className="dataset-name" title={dataset.paths.join('\n')}>{dataset.name}</span>
              <span className={`format-tag ${dataset.source.toLowerCase()}`}>{dataset.source}</span>
            </summary>
            <div className="dataset-options">
              <OffsetControl dataset={dataset} setOffset={onOffset} disabled={disabled} />
              <div className="dataset-actions">
                <label title="监听源文件并保留当前缩放"><input type="checkbox" disabled={disabled}
                  checked={watched.includes(dataset.id)} onChange={event => onWatch(dataset.id, event.target.checked)} />自动重载</label>
                <button className="text-button danger" disabled={disabled} onClick={() => onRemove(dataset.id)} aria-label={`移除 [${sourceLabel(dataset.id)}]`}>移除</button>
              </div>
              {dataset.id !== datasets[0].id && count > 0 ? <button className="match-button" onClick={() => useSession.getState().match(dataset.id)}
                title={`匹配 ${count} 个同名通道。优先叠加当前已选通道。`}>⇄ 同名通道对照 <span>{count}</span></button> : null}
            </div>
            {analog.length ? <div className="signal-section"><h3>模拟 <span>{analog.length}</span></h3>{rows(analog)}</div> : null}
            {digital.length ? <div className="signal-section"><h3>数字 <span>{digital.length}</span></h3>{rows(digital)}</div> : null}
            {signals.length === 0 ? <p className="small-empty">未找到匹配信号</p> : null}
          </details>
        </section>
      })}
      {datasets.length === 0 ? <div className="small-empty">导入后按数据集浏览模拟通道与数字信号。</div> : null}
    </div>
  </aside>
})
