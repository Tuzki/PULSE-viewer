export type Range = [number, number]
export type Kind = 'Analog' | 'Event' | 'Bool' | 'Real' | 'Time'

export interface Signal {
  id: string
  name: string
  original: string
  unit: string
  kind: Kind
}

export interface Dataset {
  id: number
  revision: number
  name: string
  source: 'PEVT' | 'CSV'
  paths: string[]
  offset: number
  range: Range
  steady: [number, number, number] | null
  signals: Signal[]
  records: number
  digitalRecords: number
  modes: number | null
  dimension: number | null
  status: string
  diagnostic: string | null
  metadata: unknown
}

export type Trace = { kind: 'signal'; id: string } | { kind: 'difference'; a: string; b: string }

export interface DisplayTrace {
  key: string
  request: Trace
  kind: Kind
  label: string
  source: string
  unit: string
  color: string
  styleKey: string
  pane: number
}

export interface Wave {
  x: Float64Array
  y: Float64Array
  count: number
  rms: number
  max: number
  markers?: { x: Float64Array; y: Float64Array }
}

export const sourceLabel = (id: number) => `DS-${id}`
export const defaultLineWidth = 1.5
export const signalKey = (dataset: Dataset, signal: Signal) => `${sourceLabel(dataset.id)}::${signal.id}`
// Namespace persisted styles by the channel and its primary file. Session
// dataset IDs can be reused when opening a different set of files.
export const signalStyleKey = (dataset: Dataset, signal: Signal) =>
  JSON.stringify([signalKey(dataset, signal), dataset.paths[0]])
export const fullLabel = (signal: Signal) => signal.name === signal.original ? signal.name : `${signal.original} · ${signal.name}`

const colors = ['#166bd0', '#17876d', '#a94f20', '#8058ba', '#b5416d', '#007f9d', '#575dac', '#8c6800']

export function traceColor(original: string, dataset = 1) {
  let hash = 0
  for (const char of original.toLowerCase()) hash = (hash * 31 + char.charCodeAt(0)) >>> 0
  return colors[(hash + 3 * (dataset - 1)) % colors.length]
}

export function number(value: number | undefined, digits = 7): string {
  if (value === undefined || !Number.isFinite(value)) return '—'
  if (value === 0) return '0'
  const abs = Math.abs(value)
  return abs < .0001 || abs >= 1e6 ? value.toExponential(4) : Number(value.toPrecision(digits)).toString()
}

export function seconds(value: number | undefined): string {
  if (value === undefined || !Number.isFinite(value)) return '—'
  const abs = Math.abs(value)
  const [scale, unit] = abs === 0 || abs >= 1 ? [1, 's'] : abs >= 1e-3 ? [1e3, 'ms']
    : abs >= 1e-6 ? [1e6, 'μs'] : abs >= 1e-9 ? [1e9, 'ns'] : [1e12, 'ps']
  return `${number(value * Number(scale), 9)} ${unit}`
}
