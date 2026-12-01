import { MIB } from './files.ts'
import type { OpenLimits } from './files.ts'

export type Layout = 'list' | 'compact' | 'grid'
export type Preferences = OpenLimits & { shortcuts: string[]; layout: Layout }
export const layoutLabels: Record<Layout, string> = { list: '列表', compact: '紧凑', grid: '网格' }

export function parseMib(value: string) {
  if (!value.trim()) return undefined
  const quantity = Number(value)
  const bytes = Math.round(quantity * MIB)
  return quantity >= 0 && Number.isSafeInteger(bytes) ? bytes : undefined
}
