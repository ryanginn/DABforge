// A slide opened large over the page (a click on any small slide), closed with Esc or a click
// beside it.
import { X } from 'lucide-react'
import { useEffect, useState } from 'react'

interface Shown {
  src: string
  caption?: string
}

let open: (s: Shown) => void = () => {}

/** Show an image large over the page. */
export const showImage = (src: string, caption?: string) => open({ src, caption })

export function Lightbox() {
  const [img, setImg] = useState<Shown | null>(null)
  useEffect(() => {
    open = setImg
    return () => {
      open = () => {}
    }
  }, [])
  useEffect(() => {
    if (!img) return
    const f = (e: KeyboardEvent) => e.key === 'Escape' && setImg(null)
    window.addEventListener('keydown', f)
    return () => window.removeEventListener('keydown', f)
  }, [img])
  if (!img) return null
  return (
    <div className="lightbox" onMouseDown={(e) => e.target === e.currentTarget && setImg(null)}>
      <figure>
        <img src={img.src} alt={img.caption ?? 'Slide'} />
        {img.caption && <figcaption>{img.caption}</figcaption>}
        <button type="button" className="icon lightbox-close" aria-label="Close" onClick={() => setImg(null)}>
          <X size={18} />
        </button>
      </figure>
    </div>
  )
}

/** A small slide that opens large. */
export function Thumb({ src, caption, className }: { src: string; caption?: string; className?: string }) {
  return (
    <button
      type="button"
      className="thumb-btn"
      title={caption}
      onClick={(e) => {
        e.stopPropagation()
        showImage(src, caption)
      }}
    >
      <img className={className ?? 'thumb mini'} src={src} alt="" />
    </button>
  )
}
