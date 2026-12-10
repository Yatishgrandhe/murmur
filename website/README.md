# Murmur — landing page

Marketing site for [Murmur](https://github.com/Yatishgrandhe/murmur), the free voice-to-text Mac app.

React + TypeScript + Vite + Framer Motion. No database, no backend.

```bash
npm install
npm run dev      # http://localhost:5173
npm run build    # static files in dist/
```

Twelve sections that alternate black, light, white and one cobalt section (most are one screen tall; Connect, Install and FAQ grow when they need to): desktop hero with a live dictation loop, mess → message with a style picker (Prompt Mode, "no questions"), 3D shortcut keys (hold, hands-free with its pause, the pill's stop button, Esc), "Hey Murmur", windows cascade (per-app and per-website styles), AI picker, Connect your AI, Dictionary + History windows, privacy, permissions, install (macOS / Windows, OS auto-detected), FAQ + download.

Download links come from the GitHub API's latest release, with the last release's assets pinned in `src/pinned-release.json` as the fallback. That file is updated automatically after each release by `.github/workflows/website-links.yml`.
