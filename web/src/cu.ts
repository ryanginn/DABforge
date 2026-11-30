// Capacity units of a sub-channel (same rules as crates/config/src/cu.rs).
const UEP_BITRATE = [32, 32, 32, 32, 32, 48, 48, 48, 48, 48, 56, 56, 56, 56, 64, 64, 64, 64, 64, 80, 80, 80, 80, 80, 96, 96, 96, 96, 96, 112, 112, 112, 112, 128, 128, 128, 128, 128, 160, 160, 160, 160, 160, 192, 192, 192, 192, 192, 224, 224, 224, 224, 224, 256, 256, 256, 256, 256, 320, 320, 320, 384, 384, 384]
const UEP_LEVEL = [5, 4, 3, 2, 1, 5, 4, 3, 2, 1, 5, 4, 3, 2, 5, 4, 3, 2, 1, 5, 4, 3, 2, 1, 5, 4, 3, 2, 1, 5, 4, 3, 2, 5, 4, 3, 2, 1, 5, 4, 3, 2, 1, 5, 4, 3, 2, 1, 5, 4, 3, 2, 1, 5, 4, 3, 2, 1, 5, 4, 2, 5, 3, 1]
const UEP_SIZE = [16, 21, 24, 29, 35, 24, 29, 35, 42, 52, 29, 35, 42, 52, 32, 42, 48, 58, 70, 40, 52, 58, 70, 84, 48, 58, 70, 84, 104, 58, 70, 84, 104, 64, 84, 96, 116, 140, 80, 104, 116, 140, 168, 96, 116, 140, 168, 208, 116, 140, 168, 208, 232, 128, 168, 192, 232, 280, 160, 208, 280, 192, 280, 416]

/** CU of `bitrate` kbps at protection "3-A", "2-B" or "UEP-3"; null if not allowed. */
export function sizeCu(bitrate: number, protection: string): number | null {
  const p = protection.trim().toUpperCase()
  const uep = p.match(/^UEP-([1-5])$/)
  if (uep) {
    const level = Number(uep[1])
    const i = UEP_BITRATE.findIndex((b, k) => b === bitrate && UEP_LEVEL[k] === level)
    return i < 0 ? null : UEP_SIZE[i]
  }
  const m = p.match(/^([1-4])-([AB])$/)
  if (!m) return null
  const level = Number(m[1])
  if (m[2] === 'A') {
    if (bitrate <= 0 || bitrate % 8) return null
    return (bitrate / 8) * [12, 8, 6, 4][level - 1]
  }
  if (bitrate <= 0 || bitrate % 32) return null
  return (bitrate / 32) * [27, 21, 18, 15][level - 1]
}
