import { useLayoutEffect, useState } from 'react'
import type { RefObject } from 'react'

export function useMeasure(ref: RefObject<HTMLElement | null>) {
  const [size, setSize] = useState({ width: 0, height: 0 })
  useLayoutEffect(() => {
    const element = ref.current
    if (!element) return
    const update = () => {
      const width = element.clientWidth
      const height = element.clientHeight
      setSize(prior => prior.width === width && prior.height === height ? prior : { width, height })
    }
    const observer = new ResizeObserver(update)
    update()
    observer.observe(element)
    return () => observer.disconnect()
  }, [ref])
  return size
}
