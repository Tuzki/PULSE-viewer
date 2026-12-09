import { create } from 'zustand'
import { persist } from 'zustand/middleware'
import { fullLabel, signalKey, signalStyleKey, sourceLabel, traceColor } from './types'
import type { Dataset, DisplayTrace, Range } from './types'

export type Tool = 'X' | 'Y' | 'XY' | 'Pan'
export type Cursor = 'A' | 'B'
export interface Pane { id: number; title: string; y: Range | null }
export interface Difference { key: string; a: string; b: string }

export type MarkerShape = 'o' | 'solid-circle' | 'triangle' | 'solid-triangle' | 'diamond' | 'solid-diamond'
export type MarkerSize = 'sm' | 'md' | 'lg'
export const defaultMarkerShape: MarkerShape = 'solid-circle'
export const defaultMarkerSize: MarkerSize = 'md'

interface TraceStyle {
  color?: string
  width?: number
  markerShape?: MarkerShape
  markerSize?: MarkerSize
}

interface TraceStyles {
  styles: Record<string, TraceStyle>
  setStyle: (key: string, update: TraceStyle) => void
}

export const useTraceStyles = create<TraceStyles>()(persist(
  set => ({
    styles: {},
    setStyle: (key, update) => set(({ styles }) => ({
      styles: { ...styles, [key]: { ...styles[key], ...update } },
    })),
  }),
  {
    name: 'pulse-viewer.trace-styles',
    version: 2,
    partialize: ({ styles }) => ({ styles }),
    migrate: persisted => {
      type PreviousStyle = Omit<TraceStyle, 'markerShape'> & { markerShape?: MarkerShape | 'x' | '+' }
      const { styles = {} } = (persisted ?? {}) as { styles?: Record<string, PreviousStyle> }
      return {
        styles: Object.fromEntries(Object.entries(styles).map(([key, { markerShape, ...style }]) => [
          key,
          { ...style, markerShape: markerShape === 'x' || markerShape === '+' ? defaultMarkerShape : markerShape },
        ])),
      }
    },
  },
))

interface Session {
  datasets: Dataset[]
  selected: Record<string, number>
  differences: Difference[]
  panes: Pane[]
  active: number
  range: Range
  fitted: boolean
  tool: Tool
  cursor: Cursor
  times: Record<Cursor, number>
  watched: number[]
  importDatasets: (datasets: Dataset[], replace: boolean) => void
  refresh: (datasets: Dataset[], preserveRange?: boolean) => void
  choose: (key: string, pane: number, checked: boolean) => void
  match: (datasetId: number) => void
  addPane: (title?: string) => number
  removePane: (id: number) => void
  addDifference: (a: string, b: string, pane: number) => void
  removeDifference: (key: string) => void
  setActive: (active: number) => void
  setRange: (range: Range) => void
  setY: (pane: number, range: Range | null) => void
  fit: () => void
  setTool: (tool: Tool) => void
  setCursor: (cursor: Cursor) => void
  setTime: (cursor: Cursor, time: number) => void
  watch: (id: number, enabled: boolean) => void
}

const initialPane: Pane = { id: 1, title: '模拟波形', y: null }

export function bounds(datasets: Dataset[]): Range {
  if (datasets.length === 0) return [0, 1]
  const start = Math.min(...datasets.map(d => d.range[0] + d.offset))
  const end = Math.max(...datasets.map(d => d.range[1] + d.offset))
  return start === end ? [start, end + Math.max(Math.abs(end) * .0001, 1e-9)] : [start, end]
}

export function channelMap(datasets: Dataset[]) {
  return new Map(datasets.flatMap(dataset => dataset.signals.map(signal => [signalKey(dataset, signal), { dataset, signal }] as const)))
}

export function matched(datasets: Dataset[], targetId: number) {
  const target = datasets.find(d => d.id === targetId)
  if (!target) return []
  const names = new Map(target.signals.filter(s => s.kind === 'Analog').map(s => [s.original.toLowerCase(), s]))
  return datasets.filter(d => d.id !== targetId).flatMap(dataset => dataset.signals.flatMap(signal => {
    if (signal.kind !== 'Analog') return []
    const peer = names.get(signal.original.toLowerCase())
    return peer ? [[signalKey(dataset, signal), signalKey(target, peer)] as const] : []
  }))
}

const finiteRange = ([a, b]: Range) => Number.isFinite(a) && Number.isFinite(b) && a < b
let nextDifference = 1

export const useSession = create<Session>((set, get) => ({
  datasets: [], selected: {}, differences: [], panes: [initialPane], active: 1,
  range: [0, 1], fitted: true, tool: 'X', cursor: 'A', times: { A: .25, B: .75 }, watched: [],
  importDatasets(datasets, replace) {
    if (!replace && get().datasets.length > 0) {
      get().refresh(datasets)
      return
    }
    const range = bounds(datasets)
    const dataset = datasets[0]
    const analog = dataset?.signals.find(s => s.original.toUpperCase() === 'VOUT' && s.kind === 'Analog')
      ?? dataset?.signals.find(s => s.kind === 'Analog')
      ?? dataset?.signals[0]
    set({ datasets, selected: dataset && analog ? { [signalKey(dataset, analog)]: 1 } : {},
      differences: [], panes: [initialPane], active: 1, range, fitted: true, watched: [],
      times: { A: range[0] + (range[1] - range[0]) * .25, B: range[0] + (range[1] - range[0]) * .75 } })
  },
  refresh(datasets, preserveRange = false) {
    set(state => {
      const channels = channelMap(datasets)
      const differences = state.differences.filter(d => channels.has(d.a) && channels.has(d.b))
      const keys = new Set(differences.map(d => d.key))
      const selected = Object.fromEntries(Object.entries(state.selected).filter(([key]) => channels.has(key) || keys.has(key)))
      return { datasets, differences, selected,
        range: state.fitted && !preserveRange ? bounds(datasets) : state.range,
        watched: state.watched.filter(id => datasets.some(d => d.id === id)) }
    })
  },
  choose(key, pane, checked) {
    set(({ selected }) => {
      const next = { ...selected }
      if (checked) next[key] = pane
      else delete next[key]
      return { selected: next }
    })
  },
  match(datasetId) {
    const state = get()
    const options = matched(state.datasets, datasetId)
    const chosen = options.filter(([a, b]) => state.selected[a] !== undefined || state.selected[b] !== undefined)
    const selection = chosen.length > 0 ? chosen : options.slice(0, 1)
    set(({ selected, active }) => {
      const next = { ...selected }
      for (const [a, b] of selection) {
        const pane = next[a] ?? next[b] ?? active
        next[a] = pane
        next[b] = pane
      }
      return { selected: next }
    })
  },
  addPane(title) {
    const state = get()
    const id = Math.max(...state.panes.map(p => p.id)) + 1
    set({ panes: [...state.panes, { id, y: null, title: title ?? `模拟波形 ${id}` }], active: id })
    return id
  },
  removePane(id) {
    set(state => {
      if (state.panes.length <= 1) return state
      const panes = state.panes.filter(p => p.id !== id)
      const active = state.active === id ? panes[0].id : state.active
      const selected = Object.fromEntries(Object.entries(state.selected).map(([key, pane]) => [key, pane === id ? active : pane]))
      return { panes, active, selected }
    })
  },
  addDifference(a, b, pane) {
    const state = get()
    const existing = state.differences.find(d => d.a === a && d.b === b)
    const key = existing?.key ?? `diff-${nextDifference++}`
    set({ differences: existing ? state.differences : [...state.differences, { key, a, b }],
      selected: { ...state.selected, [key]: pane }, active: pane })
  },
  removeDifference(key) {
    get().choose(key, get().active, false)
    set(({ differences }) => ({ differences: differences.filter(d => d.key !== key) }))
  },
  setActive(active) { set({ active }) },
  setRange(range) { if (finiteRange(range)) set({ range, fitted: false }) },
  setY(id, y) {
    if (y && !finiteRange(y)) return
    set(({ panes }) => ({ panes: panes.map(p => p.id === id ? { ...p, y } : p) }))
  },
  fit() {
    set(({ datasets, panes }) => ({ range: bounds(datasets), fitted: true,
      panes: panes.map(p => ({ ...p, y: null })) }))
  },
  setTool(tool) { set({ tool }) },
  setCursor(cursor) { set({ cursor }) },
  setTime(cursor, time) {
    if (Number.isFinite(time)) set(({ times }) => ({ times: { ...times, [cursor]: time } }))
  },
  watch(id, enabled) {
    set(({ watched }) => ({ watched: enabled ? [...new Set([...watched, id])] : watched.filter(i => i !== id) }))
  },
}))

export function displayTraces(datasets: Dataset[], selected: Record<string, number>, differences: Difference[]): DisplayTrace[] {
  const lookup = channelMap(datasets)
  const recipes = new Map(differences.map(d => [d.key, d]))
  return Object.entries(selected).flatMap<DisplayTrace>(([key, pane]) => {
    const source = lookup.get(key)
    if (source) {
      const { dataset, signal } = source
      return [{ key, pane, request: { kind: 'signal', id: key }, kind: signal.kind,
        label: fullLabel(signal), source: sourceLabel(dataset.id), unit: signal.unit,
        color: traceColor(signal.original, dataset.id), styleKey: signalStyleKey(dataset, signal) } satisfies DisplayTrace]
    }
    const recipe = recipes.get(key)
    const a = recipe && lookup.get(recipe.a)
    const b = recipe && lookup.get(recipe.b)
    if (!recipe || !a || !b) return []
    return [{ key, pane, request: { kind: 'difference', a: recipe.a, b: recipe.b }, kind: 'Analog',
      label: `${a.signal.original} − ${b.signal.original}`, source: `${sourceLabel(a.dataset.id)} − ${sourceLabel(b.dataset.id)}`,
      unit: a.signal.unit === b.signal.unit ? a.signal.unit : '', color: '#ba5426',
      styleKey: JSON.stringify(['difference', signalStyleKey(a.dataset, a.signal), signalStyleKey(b.dataset, b.signal)]) } satisfies DisplayTrace]
  })
}
