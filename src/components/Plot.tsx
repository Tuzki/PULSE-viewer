import { memo, useLayoutEffect, useMemo, useRef, useState } from 'react'
import type { MouseEvent, PointerEvent as ReactPointerEvent, RefObject } from 'react'
import uPlot from 'uplot'
import { useShallow } from 'zustand/react/shallow'
import 'uplot/dist/uPlot.min.css'
import { useMeasure } from '../measure'
import { paintMarkers } from '../markers'
import { defaultMarkerShape, defaultMarkerSize, useSession, useTraceStyles } from '../session'
import type { Cursor, MarkerShape, MarkerSize, Pane, Tool } from '../session'
import { defaultLineWidth, number, seconds } from '../types'
import { TraceStyleButton } from './TraceStyleButton'
import type { DisplayTrace, Range, Wave } from '../types'

export const AXIS_WIDTH = 68
export const AXIS_RIGHT = 22
const AXIS_BOTTOM = 34
const AXIS_TOP = 14
const EMPTY = new Float64Array(0)
const FACETS = [{ scale: 'x', sorted: 1 }, { scale: 'y', sorted: 0 }] satisfies uPlot.Series.Facet[]
const grid = { stroke: '#e5ebf1', width: 1 }
const axisFont = '11px ui-monospace, SFMono-Regular, Menlo, monospace'

type Faceted = [null, ...[Float64Array, Float64Array][]]

function facetedData(series: DisplayTrace[], waves: Map<string, Wave>): uPlot.AlignedData {
  // uPlot's mode 2 accepts independent x/y arrays. Its published type
  // declaration only describes mode 1, even when opts.mode is Faceted.
  const data: Faceted = [null, ...series.map(({ key }): [Float64Array, Float64Array] =>
    [waves.get(key)?.x ?? EMPTY, waves.get(key)?.y ?? EMPTY])]
  if (data.length === 1) data.push([EMPTY, EMPTY])
  return data as unknown as uPlot.AlignedData
}

const exactPath: uPlot.Series.PathBuilder = (plot, series, first, last) => {
  const [x, y] = (plot.data as unknown as Faceted)[series]!
  if (last < first) return null
  const path = new Path2D()
  path.moveTo(plot.valToPos(x[first], 'x', true), plot.valToPos(y[first], 'y', true))
  for (let k = first + 1; k <= last; k++) {
    path.lineTo(plot.valToPos(x[k], 'x', true), plot.valToPos(y[k], 'y', true))
  }
  if (first === last) path.lineTo(plot.valToPos(x[first], 'x', true) + 2, plot.valToPos(y[first], 'y', true))
  return { stroke: path, fill: null, clip: null, flags: 0 }
}

const markerRadii: Record<MarkerSize, number> = { sm: 2.5, md: 3.5, lg: 5 }

function drawMarkers(plot: uPlot, markers: NonNullable<Wave['markers']>, color: string, shape: MarkerShape, size: MarkerSize) {
  const { ctx, bbox } = plot
  const dpr = uPlot.pxRatio
  ctx.save()
  ctx.beginPath()
  ctx.rect(bbox.left, bbox.top, bbox.width, bbox.height)
  ctx.clip()
  paintMarkers(ctx, shape, color, markerRadii[size] * dpr, 1.25 * dpr, markers.x.length, i => [
    plot.valToPos(markers.x[i], 'x', true),
    plot.valToPos(markers.y[i], 'y', true),
  ])
  ctx.restore()
}

interface Drag {
  pointer: number
  mode: Tool | Cursor
  start: [number, number]
  x: Range
  y: Range | null
  width: number
  height: number
}

function valueAt(x: number, width: number, range: Range) {
  return range[0] + x / width * (range[1] - range[0])
}

function position(x: number, range: Range) {
  return (x - range[0]) / (range[1] - range[0]) * 100
}

function Layer({ chart, pane, folds }: {
  chart?: RefObject<uPlot | null>
  pane?: number
  folds: Range[]
}) {
  const ref = useRef<HTMLDivElement>(null)
  const drag = useRef<Drag | null>(null)
  const [selection, setSelection] = useState<{ left: number; width: number; top: number; height: number } | null>(null)
  const range = useSession(s => s.range)
  const times = useSession(s => s.times)
  const tool = useSession(s => s.tool)
  const active = useSession(s => s.cursor)

  function yRange(): Range | null {
    const scale = chart?.current?.scales.y
    return scale?.min != null && scale.max != null ? [scale.min, scale.max] : null
  }

  useLayoutEffect(() => {
    const layer = ref.current
    if (!layer) return
    function wheel(event: WheelEvent) {
      event.preventDefault()
      const state = useSession.getState()
      const box = layer!.getBoundingClientRect()
      const scale = Math.exp(Math.max(-200, Math.min(200, event.deltaY)) * .0025)
      const resize = (r: Range, anchor: number): Range => [
        anchor + (r[0] - anchor) * scale, anchor + (r[1] - anchor) * scale,
      ]
      if (event.shiftKey && pane !== undefined && chart?.current) {
        const y = chart.current.scales.y
        if (y.min != null && y.max != null) state.setY(pane, resize([y.min, y.max], valueAt(box.bottom - event.clientY, box.height, [y.min, y.max])))
      } else {
        state.setRange(resize(state.range, valueAt(event.clientX - box.left, box.width, state.range)))
      }
    }
    layer.addEventListener('wheel', wheel, { passive: false })
    return () => layer.removeEventListener('wheel', wheel)
  }, [chart, pane])

  function local(event: ReactPointerEvent<HTMLDivElement>): [number, number] {
    const box = event.currentTarget.getBoundingClientRect()
    return [
      Math.max(0, Math.min(box.width, event.clientX - box.left)),
      Math.max(0, Math.min(box.height, event.clientY - box.top)),
    ]
  }

  function start(event: ReactPointerEvent<HTMLDivElement>) {
    if (event.button !== 0 && event.button !== 1 && event.button !== 2) return
    const state = useSession.getState()
    if (pane !== undefined) state.setActive(pane)
    const start = local(event)
    const width = event.currentTarget.clientWidth
    const height = event.currentTarget.clientHeight
    const close = (['A', 'B'] as const).filter(c => Math.abs(position(times[c], range) * width / 100 - start[0]) < 7)
    const mode: Drag['mode'] = event.button !== 0 || tool === 'Pan' ? 'Pan'
      : event.altKey ? 'B' : close.includes(active) ? active : close[0] ?? (pane === undefined ? 'X' : event.shiftKey && tool === 'X' ? 'Y' : tool)
    drag.current = { mode, start, x: range, y: yRange(), width, height, pointer: event.pointerId }
    event.currentTarget.setPointerCapture(event.pointerId)
  }

  function move(event: ReactPointerEvent<HTMLDivElement>) {
    const gesture = drag.current
    if (!gesture) return
    const [x, y] = local(event)
    const state = useSession.getState()
    const { mode, start: [sx, sy], width, height } = gesture
    if (mode === 'A' || mode === 'B') {
      state.setTime(mode, valueAt(x, width, gesture.x))
    } else if (mode === 'Pan') {
      const dx = (sx - x) / width * (gesture.x[1] - gesture.x[0])
      state.setRange([gesture.x[0] + dx, gesture.x[1] + dx])
    } else {
      setSelection({
        left: mode === 'Y' ? 0 : Math.min(sx, x), width: mode === 'Y' ? width : Math.abs(sx - x),
        top: mode === 'X' ? 0 : Math.min(sy, y), height: mode === 'X' ? height : Math.abs(sy - y),
      })
    }
  }

  function finish(event: ReactPointerEvent<HTMLDivElement>) {
    const gesture = drag.current
    drag.current = null
    setSelection(null)
    if (!gesture || event.type !== 'pointerup') return
    const [x, y] = local(event)
    const state = useSession.getState()
    const { mode, start: [sx, sy], width, height } = gesture
    const dx = Math.abs(x - sx)
    const dy = Math.abs(y - sy)
    if (mode === 'A' || mode === 'B') {
      state.setCursor(mode)
      state.setTime(mode, valueAt(x, width, gesture.x))
    } else if (dx < 4 && dy < 4 && event.button === 0 && mode !== 'Pan') {
      state.setTime(state.cursor, valueAt(x, width, gesture.x))
    } else {
      if (dx >= 4 && (mode === 'X' || mode === 'XY')) state.setRange([
        valueAt(Math.min(x, sx), width, gesture.x), valueAt(Math.max(x, sx), width, gesture.x),
      ])
      if (dy >= 4 && pane !== undefined && gesture.y && (mode === 'Y' || mode === 'XY')) state.setY(pane, [
        valueAt(height - Math.max(y, sy), height, gesture.y), valueAt(height - Math.min(y, sy), height, gesture.y),
      ])
    }
  }

  function reset(event: MouseEvent) {
    event.preventDefault()
    useSession.getState().fit()
  }

  return <div ref={ref} className={`plot-layer ${tool === 'Pan' ? 'hand' : ''}`} aria-hidden="true"
    onPointerDown={start} onPointerMove={move} onPointerUp={finish} onPointerCancel={finish} onLostPointerCapture={finish}
    onContextMenu={event => event.preventDefault()} onDoubleClick={reset}>
    {folds.map(([start, end], i) => {
      const left = Math.max(0, position(start, range))
      const right = Math.min(100, position(end, range))
      return right > left ? <div className="fold-area" key={i} style={{ left: `${left}%`, width: `${right - left}%` }} /> : null
    })}
    {(['A', 'B'] as const).map(cursor => {
      const x = position(times[cursor], range)
      return x >= 0 && x <= 100 ? <div key={cursor} className={`cursor-line cursor-${cursor}`} style={{ left: `${x}%` }}><span>{cursor}</span></div> : null
    })}
    {selection ? <div className="plot-selection" style={selection} /> : null}
  </div>
}

interface PlotProps {
  pane: Pane
  active: boolean
  removable: boolean
  traces: DisplayTrace[]
  folds: Range[]
  waves: Map<string, Wave>
}

export const Plot = memo(function Plot({ pane, active, removable, traces, folds, waves }: PlotProps) {
  const range = useSession(s => s.range)
  const host = useRef<HTMLDivElement>(null)
  const chart = useRef<uPlot | null>(null)
  const { width, height } = useMeasure(host)
  const ready = width > 0 && height > 0
  const data = useMemo(() => facetedData(traces, waves), [traces, waves])
  const currentWaves = useRef(waves)
  const styles = useTraceStyles(useShallow(state => traces.map(trace => state.styles[trace.styleKey])))
  useLayoutEffect(() => { currentWaves.current = waves }, [waves])
  const series = useMemo<uPlot.Series[]>(() => [{}, ...(traces.length ? traces : [null]).map(trace => ({
    label: trace?.label, stroke: trace ? () => useTraceStyles.getState().styles[trace.styleKey]?.color ?? trace.color : undefined,
    width: defaultLineWidth, facets: FACETS, paths: exactPath, points: { show: false },
  }))], [traces])

  useLayoutEffect(() => {
    const element = host.current
    if (!ready || !element || element.clientWidth < 1 || element.clientHeight < 1) return
    const opts: uPlot.Options = {
      mode: 2,
      width: element.clientWidth, height: element.clientHeight,
      padding: [AXIS_TOP, AXIS_RIGHT, 2, 0],
      series, legend: { show: false }, cursor: { show: false }, select: { show: false, left: 0, top: 0, width: 0, height: 0 },
      hooks: {
        drawSeries: [(plot, index) => {
          const trace = traces[index - 1]
          if (!trace) return
          const markers = currentWaves.current.get(trace.key)?.markers
          if (!markers) return
          const style = useTraceStyles.getState().styles[trace.styleKey]
          drawMarkers(plot, markers, style?.color ?? trace.color,
            style?.markerShape ?? defaultMarkerShape, style?.markerSize ?? defaultMarkerSize)
        }],
      },
      scales: { x: { time: false }, y: { range: (_plot, min, max) => {
        if (min == null || max == null || !Number.isFinite(min) || !Number.isFinite(max)) return [-1, 1]
        const padding = max === min ? (Math.abs(min) * .05 || 1) : (max - min) * .07
        return [min - padding, max + padding]
      } } },
      axes: [
        { scale: 'x', size: AXIS_BOTTOM - 2, stroke: '#56677e', font: axisFont, grid,
          ticks: { stroke: '#c6d1dd', size: 5 }, space: 95,
          values: (_plot, values) => values.map(seconds) },
        { scale: 'y', size: AXIS_WIDTH, stroke: '#56677e', font: axisFont, grid,
          ticks: { stroke: '#c6d1dd', size: 5 }, space: 30,
          values: (_plot, values) => values.map(value => {
            const magnitude = Math.abs(value)
            if (magnitude !== 0 && (magnitude < 1e-4 || magnitude >= 1e6)) {
              const [mantissa, exponent] = value.toExponential(2).split('e')
              return `${Number(mantissa)}e${exponent}`
            }
            return number(value, 5)
          }) },
      ],
    }
    const blank = [null, ...series.slice(1).map(() => [EMPTY, EMPTY])] as unknown as uPlot.AlignedData
    const plot = new uPlot(opts, blank, element)
    chart.current = plot
    return () => { chart.current = null; plot.destroy() }
  }, [ready, series, traces])

  useLayoutEffect(() => {
    const plot = chart.current
    if (!plot) return
    styles.forEach((style, i) => { plot.series[i + 1].width = style?.width ?? defaultLineWidth })
    plot.redraw(false, false)
  }, [ready, series, styles])

  useLayoutEffect(() => {
    if (ready && chart.current) chart.current.setSize({ width, height })
  }, [ready, width, height, series])

  useLayoutEffect(() => {
    const plot = chart.current
    if (!plot || !ready) return
    plot.batch(() => {
      plot.setData(data, false)
      plot.setScale('x', { min: range[0], max: range[1] })
      if (pane.y) plot.setScale('y', { min: pane.y[0], max: pane.y[1] })
      else plot.setScale('y', { min: null, max: null } as unknown as { min: number; max: number })
    })
  }, [ready, data, range, pane.y, series])

  return <section className={`pane ${active ? 'active-pane' : ''}`} aria-label={pane.title}>
    <header className="pane-bar">
      <button className="pane-title" onClick={() => useSession.getState().setActive(pane.id)}><i />{pane.title}</button>
      <div className="pane-legend">
        {traces.map(trace => <span className="legend-entry" key={trace.key} title={trace.label}>
          <TraceStyleButton styleKey={trace.styleKey} defaultColor={trace.color} label={`[${trace.source}] ${trace.label}`} line />
          <code>[{trace.source}]</code>{trace.label}{trace.unit ? <em>{trace.unit}</em> : null}
        </span>)}
      </div>
      <button className="text-button" onClick={() => useSession.getState().setY(pane.id, null)} title="恢复自动 Y 轴">Y 自动</button>
      {removable ? <button className="icon-button" onClick={() => useSession.getState().removePane(pane.id)} aria-label={`移除 ${pane.title}`}>×</button> : null}
    </header>
    <div className="plot-body">
      <div className="plot-host" ref={host} />
      <Layer chart={chart} pane={pane.id} folds={folds} />
      {!traces.length ? <div className="plot-hint">在信号树中勾选通道以显示波形</div> : null}
    </div>
  </section>
})

function Lane({ trace, wave, range, width }: { trace: DisplayTrace; wave?: Wave; range: Range; width: number }) {
  const canvas = useRef<HTMLCanvasElement>(null)
  const height = 32
  const style = useTraceStyles(state => state.styles[trace.styleKey])
  const color = style?.color ?? trace.color
  const lineWidth = style?.width ?? defaultLineWidth
  useLayoutEffect(() => {
    const ctx = canvas.current?.getContext('2d')
    if (!ctx || !canvas.current || !(width > 0)) return
    const dpr = window.devicePixelRatio || 1
    canvas.current.width = Math.round(width * dpr)
    canvas.current.height = Math.round(height * dpr)
    ctx.scale(dpr, dpr)
    ctx.strokeStyle = '#edf1f6'
    ctx.beginPath()
    for (let step = 0; step <= 10; step++) {
      ctx.moveTo(step * width / 10, 0)
      ctx.lineTo(step * width / 10, height)
    }
    ctx.stroke()
    if (!wave?.x.length) return
    const isEvent = trace.kind === 'Event'
    let low = 0, high = 1
    if (trace.kind === 'Real' || trace.kind === 'Time') {
      low = Infinity; high = -Infinity
      for (const value of wave.y) { low = Math.min(low, value); high = Math.max(high, value) }
    }
    const y = (value: number) => high === low ? height / 2 : height - 5 - (height - 10) * (value - low) / (high - low)
    const x = (value: number) => position(value, range) / 100 * width
    ctx.strokeStyle = color
    ctx.lineWidth = lineWidth
    ctx.beginPath()
    if (isEvent) {
      for (const t of wave.x) { ctx.moveTo(x(t), height - 5); ctx.lineTo(x(t), 5) }
    } else {
      ctx.moveTo(x(wave.x[0]), y(wave.y[0]))
      for (let i = 1; i < wave.x.length; i++) {
        ctx.lineTo(x(wave.x[i]), y(wave.y[i - 1]))
        ctx.lineTo(x(wave.x[i]), y(wave.y[i]))
      }
    }
    ctx.stroke()
  }, [trace.kind, wave, range, width, color, lineWidth])

  return <div className="lane">
    <div className="lane-label" title={`[${trace.source}] ${trace.label}`}><span className="line-key" aria-hidden="true" style={{ color, borderTopWidth: lineWidth }} />{trace.label}<small>{trace.kind.toUpperCase()}</small></div>
    <canvas ref={canvas} style={{ width, height }} aria-label={`[${trace.source}] ${trace.label} 数字波形`} />
  </div>
}

export const DigitalLanes = memo(function DigitalLanes({ traces, waves, folds }: {
  traces: DisplayTrace[]; waves: Map<string, Wave>; folds: Range[]
}) {
  const host = useRef<HTMLDivElement>(null)
  const { width } = useMeasure(host)
  const range = useSession(s => s.range)
  return <section className="digital" aria-label="数字泳道">
    <header className="pane-bar"><strong>数字泳道</strong><span className="muted">{traces.length ? `${traces.length} 个信号` : '勾选数字信号以查看变化沿'}</span></header>
    <div className="digital-body" ref={host}>
      {traces.map(trace => <Lane key={trace.key} trace={trace} wave={waves.get(trace.key)}
        range={range} width={Math.max(0, width - AXIS_WIDTH - AXIS_RIGHT)} />)}
      {traces.length ? <Layer folds={folds} /> : null}
    </div>
  </section>
})
