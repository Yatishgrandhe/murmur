import pinned from './pinned-release.json';

export const REPO = 'https://github.com/Yatishgrandhe/murmur';
export const RELEASES = `${REPO}/releases/latest`;
/**
 * Pinned fallback when the GitHub API can't be reached. pinned-release.json is rewritten by
 * scripts/pin-website-release.mjs after every release (.github/workflows/website-links.yml):
 * don't edit it by hand.
 */
const asset = (a: { tag: string; name: string }) => `${REPO}/releases/download/${a.tag}/${a.name}`;
export const WIN_EXE = asset(pinned.exe);
export const MAC_DMG = asset(pinned.dmg);

export type OS = 'mac' | 'windows';
type NavigatorUA = Navigator & { userAgentData?: { platform?: string } };

export function detectOS(): OS {
  if (typeof navigator === 'undefined') return 'mac';
  const forced = new URLSearchParams(location.search).get('os');
  if (forced === 'mac' || forced === 'windows') return forced; // ?os=windows to preview the other OS
  const nav = navigator as NavigatorUA;
  const platform = (nav.userAgentData?.platform || nav.platform || nav.userAgent).toLowerCase();
  return /^win|windows/.test(platform) ? 'windows' : 'mac';
}

export const OS_NAME: Record<OS, string> = { mac: 'Mac', windows: 'Windows' };

/** Keycaps per OS. Windows keys are words, never ⌘/⌥ glyphs. Alt+Space opens the window menu on Windows, hence Ctrl+Shift+Space. */
export const SHORTCUT: Record<OS, string[]> = { mac: ['⌥', 'Space'], windows: ['Ctrl', 'Shift', 'Space'] };
export const PASTE: Record<OS, string[]> = { mac: ['⌘', 'V'], windows: ['Ctrl', 'V'] };
export const KEY_NAME: Record<string, string> = { '⌥': 'Option', '⌘': 'Command' };
export const shortcutText = (os: OS) => (os === 'mac' ? '⌥ Space' : 'Ctrl + Shift + Space');


/* ---------- Latest installers (.exe and .dmg), looked up from GitHub Releases ---------- */
export type MacDownload = { url: string; size: string };
export type Installer = { url: string; size: string; tag: string; dmg: MacDownload | null };
const mb = (bytes: number) => `${(bytes / 1048576).toFixed(1)} MB`;
export const FALLBACK_INSTALLER: Installer = { url: WIN_EXE, size: mb(pinned.exe.size), tag: pinned.tag, dmg: { url: MAC_DMG, size: mb(pinned.dmg.size) } };

let pending: Promise<Installer> | null = null;
/** One request per page load; falls back to the pinned installers if GitHub can't be reached. */
export function latestInstaller(): Promise<Installer> {
  pending ??= fetch('https://api.github.com/repos/Yatishgrandhe/murmur/releases/latest', { headers: { Accept: 'application/vnd.github+json' } })
    .then((r) => (r.ok ? r.json() : Promise.reject(r.status)))
    .then((rel: { tag_name: string; assets: { name: string; size: number; browser_download_url: string }[] }) => {
      const exe = rel.assets.find((a) => /x64-setup\.exe$/i.test(a.name));
      const dmg = rel.assets.find((a) => /aarch64\.dmg$/i.test(a.name)) ?? rel.assets.find((a) => /\.dmg$/i.test(a.name));
      const mac = dmg ? { url: dmg.browser_download_url, size: mb(dmg.size) } : FALLBACK_INSTALLER.dmg;
      if (!exe) return { ...FALLBACK_INSTALLER, dmg: mac };
      return { url: exe.browser_download_url, size: mb(exe.size), tag: rel.tag_name, dmg: mac };
    })
    .catch(() => FALLBACK_INSTALLER);
  return pending;
}
