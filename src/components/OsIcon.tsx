import type { ReactNode } from 'react'
import {
  siAlmalinux,
  siAlpinelinux,
  siApple,
  siArchlinux,
  siCentos,
  siDebian,
  siFedora,
  siFreebsd,
  siGentoo,
  siKalilinux,
  siLinux,
  siLinuxmint,
  siManjaro,
  siMikrotik,
  siNetbsd,
  siNixos,
  siOpenbsd,
  siOpensuse,
  siOpenwrt,
  siPopos,
  siRaspberrypi,
  siRedhat,
  siRockylinux,
  siSuse,
  siUbuntu
} from 'simple-icons'

export interface OsBrand {
  name: string
  path: string
  /** Tuned for the dark UI: several of the official colours vanish on it. */
  color: string
}

const brand = (icon: { title: string; path: string }, color: string): OsBrand => ({
  name: icon.title,
  path: icon.path,
  color
})

const LINUX = brand(siLinux, '#f5cd47')
const OPENSUSE = brand(siOpensuse, '#7cc52f')
const SUSE = brand(siSuse, '#5fd08a')

/** Keyed by the `ID` of /etc/os-release, or the name `detectOs` gives otherwise. */
const BRANDS: Record<string, OsBrand> = {
  ubuntu: brand(siUbuntu, '#f2703d'),
  debian: brand(siDebian, '#e0486a'),
  raspbian: brand(siRaspberrypi, '#e0457b'),
  centos: brand(siCentos, '#b28ef5'),
  fedora: brand(siFedora, '#5fa8e8'),
  rhel: brand(siRedhat, '#f0524f'),
  rocky: brand(siRockylinux, '#2fd39a'),
  almalinux: brand(siAlmalinux, '#6ab7f5'),
  alpine: brand(siAlpinelinux, '#5aa9d6'),
  arch: brand(siArchlinux, '#3ba7e6'),
  manjaro: brand(siManjaro, '#35bfa4'),
  opensuse: OPENSUSE,
  'opensuse-leap': OPENSUSE,
  'opensuse-tumbleweed': OPENSUSE,
  sles: SUSE,
  sled: SUSE,
  kali: brand(siKalilinux, '#6f9fd8'),
  linuxmint: brand(siLinuxmint, '#86be43'),
  pop: brand(siPopos, '#48b9c7'),
  nixos: brand(siNixos, '#7e9fe0'),
  gentoo: brand(siGentoo, '#9d8fd6'),
  openwrt: brand(siOpenwrt, '#00b5e2'),
  freebsd: brand(siFreebsd, '#e5524f'),
  openbsd: brand(siOpenbsd, '#f2ca30'),
  netbsd: brand(siNetbsd, '#ff8a3d'),
  macos: brand(siApple, '#cfd5df'),
  routeros: brand(siMikrotik, '#9aa6b8'),
  linux: LINUX
}

/**
 * The logo for a detected system. A system with an /etc/os-release we have no
 * logo for is still some Linux, so it gets the penguin; null means there is
 * nothing to show (not looked up yet, or the server would not say).
 */
export function osBrand(os: string | undefined): OsBrand | null {
  if (!os || os === 'unknown' || os === 'windows') return null
  return BRANDS[os] ?? LINUX
}

export function OsIcon(props: {
  os: string | undefined
  size: number
  /** Shown while the system is not known. */
  fallback: ReactNode
}): ReactNode {
  const found = osBrand(props.os)
  if (!found) return props.fallback
  return (
    <svg
      width={props.size}
      height={props.size}
      viewBox="0 0 24 24"
      fill="currentColor"
      role="img"
      aria-label={found.name}
    >
      <path d={found.path} />
    </svg>
  )
}
