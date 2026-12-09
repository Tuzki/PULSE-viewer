import { invoke } from '@tauri-apps/api/core'
import { useEffect, useMemo, useRef, useState } from 'react'
import type { DisplayTrace, Range, Wave } from './types'

function decode(buffer: ArrayBuffer, traces: DisplayTrace[]) {
  const view = new Float64Array(buffer)
  if (view[0] !== traces.length) throw new Error('波形帧通道数不匹配')
  const output = new Map<string, Wave>()
  let next = 1
  for (const trace of traces) {
    const size = view[next]
    const count = view[next + 1]
    const rms = view[next + 2]
    const max = view[next + 3]
    const markerCount = view[next + 4]
    next += 5
    if (!Number.isSafeInteger(size) || size < 0 || !Number.isSafeInteger(markerCount) ||
      markerCount < 0 || markerCount > 100 || next + 2 * (size + markerCount) > view.length) throw new Error('波形帧长度无效')
    const x = view.subarray(next, next + size)
    const y = view.subarray(next + size, next + 2 * size)
    next += 2 * size
    const markers = markerCount > 0 ? {
      x: view.subarray(next, next + markerCount),
      y: view.subarray(next + markerCount, next + 2 * markerCount),
    } : undefined
    output.set(trace.key, { x, y, count, rms, max, markers })
    next += 2 * markerCount
  }
  if (next !== view.length) throw new Error('波形帧含额外字节')
  return output
}

// One in-flight request per subscriber. Superseded drag/resize requests
// are dropped before dispatch and results are discarded if the view changed.
function useLatestRequest<T>(run: () => Promise<T>, empty: T, delay: number, onError: (error: string) => void, whilePending?: (value: T) => T) {
  const [response, setResponse] = useState<{ value: T; run: () => Promise<T> } | null>(null)
  const queue = useRef(Promise.resolve())
  useEffect(() => {
    let current = true
    const timer = window.setTimeout(() => {
      queue.current = queue.current.then(async () => {
        if (!current) return
        try {
          const value = await run()
          if (current) setResponse({ value, run })
        } catch (error) {
          if (current) onError(String(error))
        }
      })
    }, delay)
    return () => { current = false; window.clearTimeout(timer) }
  }, [run, delay, onError])
  return useMemo(() => {
    if (!response) return empty
    if (response.run === run) return response.value
    return whilePending?.(response.value) ?? empty
  }, [response, run, empty, whilePending])
}

const emptyWaves = new Map<string, Wave>()
const emptyCursors = new Map<string, Range>()

function clearStaleMarkers(waves: Map<string, Wave>) {
  if (![...waves.values()].some(wave => wave.markers)) return waves
  return new Map([...waves].map(([key, wave]) => [key, wave.markers ? { ...wave, markers: undefined } : wave]))
}

export function useWindow(request: () => Promise<Map<string, Wave>>, onError: (error: string) => void, difference = false) {
  return useLatestRequest(request, emptyWaves, difference ? 85 : 18, onError, difference ? undefined : clearStaleMarkers)
}

export async function windowData(traces: DisplayTrace[], range: Range, width: number) {
  if (traces.length === 0 || width < 1) return emptyWaves
  const bytes = await invoke<ArrayBuffer>('window_query', {
    traces: traces.map(trace => trace.request),
    view: { start: range[0], end: range[1], width },
  })
  return decode(bytes, traces)
}

export function useCursors(request: () => Promise<Map<string, Range>>, onError: (error: string) => void) {
  return useLatestRequest(request, emptyCursors, 24, onError)
}

export async function cursorData(traces: DisplayTrace[], times: Range) {
  if (traces.length === 0) return emptyCursors
  const values = new Float64Array(await invoke<ArrayBuffer>('cursor_query', {
    traces: traces.map(trace => trace.request), times,
  }))
  if (values.length !== traces.length * 2) throw new Error('游标响应长度无效')
  return new Map(traces.map((trace, i) => [trace.key, [values[2 * i], values[2 * i + 1]] as Range]))
}
