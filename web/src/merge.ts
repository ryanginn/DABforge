// Three-way merge of configs: the changes made in this browser (from `base`, the config as it was
// loaded, to `mine`) put onto the config saved meanwhile by someone else (`theirs`: another
// browser, the slide editor, a script over the API). Saving the whole edited copy would undo
// what they saved.

type J = any // eslint-disable-line @typescript-eslint/no-explicit-any

export interface Merged {
  value: J
  /** where both changed the same thing differently ("station one, label") */
  conflicts: string[]
}

export function same(a: J, b: J): boolean {
  if (a === b) return true
  if (typeof a !== 'object' || typeof b !== 'object' || a === null || b === null) return false
  if (Array.isArray(a) !== Array.isArray(b)) return false
  if (Array.isArray(a)) return a.length === b.length && a.every((x, i) => same(x, b[i]))
  const ka = Object.keys(a).filter((k) => a[k] !== undefined)
  const kb = Object.keys(b).filter((k) => b[k] !== undefined)
  return ka.length === kb.length && ka.every((k) => same(a[k], b[k]))
}

const isObj = (x: J) => typeof x === 'object' && x !== null && !Array.isArray(x)

/** What an item of a list is known by: its id, else the station or exchanged station it is. */
function keyOf(x: J): string | undefined {
  if (!isObj(x)) return undefined
  if (typeof x.id === 'string' && x.id) return `id:${x.id}`
  if (typeof x.station === 'string' && x.station) return `station:${x.station}`
  if (typeof x.take === 'string' && x.take) return `take:${x.take}`
  return undefined
}

/** The keys of a list, or null when not every item has one of its own. */
function keysOf(list: J): string[] | null {
  if (!Array.isArray(list)) return null
  const keys = list.map(keyOf)
  if (keys.some((k) => k === undefined) || new Set(keys).size !== keys.length) return null
  return keys as string[]
}

export function merge3(base: J, mine: J, theirs: J): Merged {
  const conflicts: string[] = []
  const value = walk(base, mine, theirs, [], conflicts)
  return { value, conflicts }
}

function walk(base: J, mine: J, theirs: J, at: string[], conflicts: string[]): J {
  if (same(mine, base)) return theirs
  if (same(theirs, base) || same(mine, theirs)) return mine
  // both changed it: look inside
  if (isObj(mine) && isObj(theirs)) {
    const b = isObj(base) ? base : {}
    const out: J = {}
    const keys = [...Object.keys(theirs), ...Object.keys(mine).filter((k) => !(k in theirs))]
    for (const k of keys) {
      const v = walk(b[k], mine[k], theirs[k], [...at, k], conflicts)
      if (v !== undefined) out[k] = v
    }
    return out
  }
  const kb = keysOf(base ?? [])
  const km = keysOf(mine)
  const kt = keysOf(theirs)
  if (kb && km && kt) {
    const find = (list: J[], keys: string[], k: string) => {
      const i = keys.indexOf(k)
      return i < 0 ? undefined : list[i]
    }
    const out: J[] = []
    // in the order they have it now, without what was taken out here
    for (const k of kt) {
      const v = walk(find(base ?? [], kb, k), find(mine, km, k), find(theirs, kt, k), [...at, k.replace(/^\w+:/, '')], conflicts)
      if (v !== undefined) out.push(v)
    }
    // what was added here, and what was changed here but taken out there
    for (const k of km) {
      if (kt.includes(k)) continue
      const was = find(base ?? [], kb, k)
      if (was === undefined) out.push(find(mine, km, k))
      else if (!same(was, find(mine, km, k))) conflicts.push([...at, k.replace(/^\w+:/, '')].join(', ') + ' (removed there)')
    }
    return out
  }
  conflicts.push(at.join(', ') || 'the whole config')
  return mine
}
