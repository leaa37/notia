/** The Iconify packs, served by the `notia-iconify-packs` Vite plugin. */
declare module 'virtual:notia-iconify-packs' {
  import type { IconifyJSON } from '@iconify/types'

  export type IconifyPackName = 'fa' | 'fa-solid' | 'fa-brands' | 'gcp' | 'simple-icons'

  /** The pack's icons, or null when it could not be loaded. */
  export function loadIconifyPack(pack: IconifyPackName): Promise<IconifyJSON | null>
}
