import type { MarkerShape } from './session'

export function paintMarkers(
  ctx: CanvasRenderingContext2D,
  shape: MarkerShape,
  color: string,
  halfWidth: number,
  outlineWidth: number,
  count: number,
  pointAt: (index: number) => readonly [number, number],
) {
  const solid = shape.startsWith('solid-')
  const inset = solid ? 0 : outlineWidth / 2
  // The stroke is centered on its path. Inset the path so that its outer
  // edge has the same width as the filled shape, including the mitered tips.
  const circleRadius = halfWidth - inset
  const diamondRadius = halfWidth - Math.SQRT2 * inset
  const triangleRadius = (2 * halfWidth) / Math.sqrt(3) - 2 * inset
  const triangleHalfWidth = (Math.sqrt(3) * triangleRadius) / 2

  ctx.save()
  ctx.beginPath()
  for (let index = 0; index < count; index++) {
    const [x, y] = pointAt(index)
    switch (shape) {
      case 'o':
      case 'solid-circle':
        ctx.moveTo(x + circleRadius, y)
        ctx.arc(x, y, circleRadius, 0, 2 * Math.PI)
        break
      case 'triangle':
      case 'solid-triangle':
        ctx.moveTo(x, y - triangleRadius)
        ctx.lineTo(x + triangleHalfWidth, y + triangleRadius / 2)
        ctx.lineTo(x - triangleHalfWidth, y + triangleRadius / 2)
        ctx.closePath()
        break
      case 'diamond':
      case 'solid-diamond':
        ctx.moveTo(x, y - diamondRadius)
        ctx.lineTo(x + diamondRadius, y)
        ctx.lineTo(x, y + diamondRadius)
        ctx.lineTo(x - diamondRadius, y)
        ctx.closePath()
        break
    }
  }

  if (solid) {
    ctx.fillStyle = color
    ctx.fill()
  } else {
    ctx.strokeStyle = color
    ctx.lineWidth = outlineWidth
    ctx.lineJoin = 'miter'
    ctx.miterLimit = 3
    ctx.stroke()
  }
  ctx.restore()
}
