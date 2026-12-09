import { useId, useLayoutEffect, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { paintMarkers } from '../markers'
import { defaultMarkerShape, defaultMarkerSize, useTraceStyles } from '../session'
import type { MarkerShape, MarkerSize } from '../session'
import { defaultLineWidth } from '../types'

const colors = [
  '#111827', '#374151', '#64748b', '#94a3b8', '#cbd5e1', '#475569', '#1e293b', '#000000',
  '#7f1d1d', '#a91d27', '#d62839', '#ef4444', '#fb7185', '#a21caf', '#b5416d', '#e11d69',
  '#853014', '#a94f20', '#ba5426', '#ea580c', '#f97316', '#8c6800', '#ca8a04', '#f5b61e',
  '#365314', '#4d7c0f', '#65a30d', '#84cc16', '#166534', '#15803d', '#16a34a', '#22c55e',
  '#134e4a', '#0f766e', '#17876d', '#0d9488', '#14b8a6', '#155e75', '#007f9d', '#0891b2',
  '#172554', '#1e40af', '#155bc0', '#166bd0', '#3b82f6', '#0284c7', '#0ea5e9', '#38bdf8',
  '#312e81', '#4338ca', '#575dac', '#6366f1', '#6d28d9', '#8058ba', '#9333ea', '#a855f7',
  '#581c87', '#86198f', '#c026d3', '#d946ef', '#831843', '#be185d', '#db2777', '#f472b6',
]
const widths = [1, 1.5, 2, 2.5, 3]
const shapes: { value: MarkerShape; label: string }[] = [
  { value: 'o', label: '空心圆' },
  { value: 'solid-circle', label: '实心圆' },
  { value: 'triangle', label: '空心三角' },
  { value: 'solid-triangle', label: '实心三角' },
  { value: 'diamond', label: '空心菱形' },
  { value: 'solid-diamond', label: '实心菱形' },
]
const sizes: { value: MarkerSize; label: string }[] = [
  { value: 'sm', label: '小' },
  { value: 'md', label: '中' },
  { value: 'lg', label: '大' },
]

function MarkerPreview({ shape, selected }: { shape: MarkerShape; selected: boolean }) {
  const preview = useRef<HTMLCanvasElement>(null)
  useLayoutEffect(() => {
    const canvas = preview.current
    const ctx = canvas?.getContext('2d')
    if (!canvas || !ctx) return
    const size = 16
    canvas.width = canvas.height = Math.round(size * window.devicePixelRatio)
    const scale = canvas.width / size
    const color = getComputedStyle(canvas).color
    paintMarkers(ctx, shape, color, 5 * scale, 1.25 * scale, 1, () => [8 * scale, 8 * scale])
  }, [shape, selected])
  return <canvas ref={preview} width={16} height={16} aria-hidden="true" />
}

interface Props {
  styleKey: string
  defaultColor: string
  label: string
  line?: boolean
}

export function TraceStyleButton({ styleKey, defaultColor, label, line = false }: Props) {
  const override = useTraceStyles(s => s.styles[styleKey])
  const color = override?.color ?? defaultColor
  const width = override?.width ?? defaultLineWidth
  const markerShape = override?.markerShape ?? defaultMarkerShape
  const markerSize = override?.markerSize ?? defaultMarkerSize
  const [open, setOpen] = useState(false)
  const id = useId()
  const anchor = useRef<HTMLButtonElement>(null)
  const panel = useRef<HTMLDivElement>(null)

  useLayoutEffect(() => {
    const button = anchor.current
    const box = panel.current
    if (!open || !button || !box) return
    const rect = button.getBoundingClientRect()
    const margin = 8
    box.style.left = `${Math.max(margin, Math.min(rect.left, window.innerWidth - box.offsetWidth - margin))}px`
    const below = rect.bottom + 5
    box.style.top = `${below + box.offsetHeight <= window.innerHeight - margin
      ? below : Math.max(margin, rect.top - box.offsetHeight - 5)}px`
    const selected = box.querySelector<HTMLButtonElement>('.swatch[aria-pressed="true"]')
    const firstSwatch = selected ?? box.querySelector<HTMLButtonElement>('.swatch')
    firstSwatch?.focus({ preventScroll: true })

    const outside = (event: PointerEvent) => {
      if (event.target instanceof Node && !button.contains(event.target) && !box.contains(event.target)) setOpen(false)
    }
    const escape = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return
      event.preventDefault()
      event.stopPropagation()
      setOpen(false)
      button.focus({ preventScroll: true })
    }
    const close = () => setOpen(false)
    document.addEventListener('pointerdown', outside)
    document.addEventListener('keydown', escape, true)
    window.addEventListener('resize', close)
    window.addEventListener('scroll', close, true)
    return () => {
      document.removeEventListener('pointerdown', outside)
      document.removeEventListener('keydown', escape, true)
      window.removeEventListener('resize', close)
      window.removeEventListener('scroll', close, true)
    }
  }, [open])

  const selectedColor = Math.max(0, colors.indexOf(color))
  return <>
    <button ref={anchor} type="button" className="trace-style-trigger" aria-label={`设置 ${label} 样式`}
      aria-haspopup="dialog" aria-expanded={open} aria-controls={open ? id : undefined}
      title={`设置 ${label} 样式`} style={{ color }} onClick={() => setOpen(value => !value)}>
      <span className="channel-dot" aria-hidden="true" />
    </button>
    {line ? <span className="line-key" style={{ color, borderTopWidth: width }} aria-hidden="true" /> : null}
    {open ? createPortal(
      <div className="trace-style-panel" id={id} ref={panel} role="dialog" aria-label={`${label} 样式`}>
        <div className="swatches" role="group" aria-label="曲线颜色">
          {colors.map((value, index) => <button key={value} type="button" className="swatch" style={{ background: value }}
            aria-label={`颜色 ${value}`} title={value} aria-pressed={color === value} tabIndex={index === selectedColor ? 0 : -1}
            onKeyDown={event => {
              const step = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -8, ArrowDown: 8 }[event.key]
              if (step === undefined) return
              event.preventDefault()
              const swatches = event.currentTarget.parentElement?.querySelectorAll('button')
              swatches?.[(index + step + colors.length) % colors.length]?.focus()
            }}
            onClick={() => useTraceStyles.getState().setStyle(styleKey, { color: value })} />)}
        </div>
        <div className="trace-options" role="group" aria-label="线宽">
          <span>线宽</span>
          {widths.map(value => <button key={value} type="button" aria-label={`线宽 ${value} px`}
            aria-pressed={width === value} onClick={() => useTraceStyles.getState().setStyle(styleKey, { width: value })}>
            {value}
          </button>)}
        </div>
        <div className="marker-options" role="group" aria-label="点标记">
          <strong>点标记</strong>
          <div className="trace-options marker-shapes" role="group" aria-label="标记形状">
            <span>形状</span>
            {shapes.map(({ value, label }) => <button key={value} type="button"
              aria-label={`标记形状 ${label}`} title={label} aria-pressed={markerShape === value}
              onClick={() => useTraceStyles.getState().setStyle(styleKey, { markerShape: value })}>
              <MarkerPreview shape={value} selected={markerShape === value} />
            </button>)}
          </div>
          <div className="trace-options" role="group" aria-label="标记大小">
            <span>大小</span>
            {sizes.map(({ value, label }) => <button key={value} type="button"
              aria-label={`标记大小 ${label}`} aria-pressed={markerSize === value}
              onClick={() => useTraceStyles.getState().setStyle(styleKey, { markerSize: value })}>
              {label}
            </button>)}
          </div>
        </div>
      </div>, document.body) : null}
  </>
}
