#!/usr/bin/env node
// Points the website's fallback download links (website/src/pinned-release.json) at a release's
// installers. Run by .github/workflows/website-links.yml after each release; also works locally:
//   node scripts/pin-website-release.mjs v0.7.6        (GITHUB_TOKEN optional, avoids rate limits)
// A platform missing from the release (e.g. a Windows-only rebuild) keeps its previous pin.
import { readFile, writeFile } from 'node:fs/promises';

const REPO = process.env.REPO || 'Yatishgrandhe/murmur';
const FILE = new URL('../website/src/pinned-release.json', import.meta.url);
const tag = process.argv[2];
if (!/^v\d+\.\d+\.\d+$/.test(tag ?? '')) {
  console.error('usage: pin-website-release.mjs vX.Y.Z');
  process.exit(2);
}

const headers = { Accept: 'application/vnd.github+json', 'User-Agent': 'murmur-pin-website-release' };
if (process.env.GITHUB_TOKEN) headers.Authorization = `Bearer ${process.env.GITHUB_TOKEN}`;
const res = await fetch(`https://api.github.com/repos/${REPO}/releases/tags/${tag}`, { headers });
if (!res.ok) {
  console.error(`GitHub API: release ${tag} -> HTTP ${res.status}`);
  process.exit(1);
}
const rel = await res.json();
if (rel.draft || rel.prerelease) {
  console.log(`${tag} is a ${rel.draft ? 'draft' : 'prerelease'}: website pin left as is`);
  process.exit(0);
}

// Same patterns the site uses for the live lookup (website/src/site.ts).
const pick = (re) => rel.assets.find((a) => re.test(a.name));
const found = { exe: pick(/x64-setup\.exe$/i), dmg: pick(/aarch64\.dmg$/i) ?? pick(/\.dmg$/i) };

const old = JSON.parse(await readFile(FILE, 'utf8'));
const next = { tag, exe: old.exe, dmg: old.dmg };
for (const k of ['exe', 'dmg']) {
  const a = found[k];
  if (a) next[k] = { name: a.name, size: a.size, tag };
  else console.log(`${tag} has no ${k}: keeping ${old[k].tag}/${old[k].name}`);
}
if (!found.exe && !found.dmg) {
  console.log(`${tag} has no installers: website pin left as is`);
  process.exit(0);
}

// Rebuilding an older release must not send visitors back to it.
const num = (t) => t.slice(1).split('.').map(Number);
const [a, b] = [num(tag), num(old.tag)];
const diff = a.map((n, i) => n - b[i]).find((d) => d) ?? 0;
if (diff < 0) {
  console.log(`${tag} is older than ${old.tag}: website pin left as is`);
  process.exit(0);
}

const text = `${JSON.stringify(next, null, 2)}\n`;
if (text === `${JSON.stringify(old, null, 2)}\n`) console.log(`Website already pinned to ${tag}`);
else {
  await writeFile(FILE, text);
  console.log(`Website download fallback pinned to ${tag}`);
}
