// Onboarding (the setup window) end to end: loads the real ui/index.html + ui/app.js in jsdom,
// with a fake Tauri bridge in place of the Rust side, and walks a fresh install through setup.
import { test, afterEach } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { JSDOM } from 'jsdom';

const UI = new URL('../../ui/', import.meta.url);
// every window opened by a test is closed after it (its animation loops would keep node alive)
const open = [];
afterEach(() => { while (open.length) open.pop().close(); });

/** Boots the settings window. `state` overrides what the backend reports. */
async function boot({ settings = {}, history = [], perms, provider } = {}) {
  const calls = [];
  const handlers = {};
  const errors = [];
  let saved = {
    shortcut: 'Alt+Space', provider: 'claude', style: 'clean', custom_prompt: '', language: 'en', claude_model: 'haiku', codex_model: '',
    anthropic_model: 'claude-haiku-5-5', openai_model: 'gpt-5-mini', voice: 'local', app_styles: true, voice_edit: true, context_styles: {},
    auto_update: true, dictionary: [], restore_clipboard: false, wake_word: false, wake_phrase: 'Hey Murmur', sounds: true,
    end_pause_ms: 1000, prompt_questions: true, onboarded: false, last_version: '', ...settings,
  };
  const backend = {
    get_state: () => ({
      settings: saved, history, platform: 'macos', vibrancy: false, defaultShortcut: 'Alt+Space', launchAtLogin: false, version: '0.0.0-test',
      speech: { engine: 'local', ready: true, can_request: false, on_device: true, detail: 'bundled model' },
      systemSpeech: { engine: 'apple', ready: true, can_request: false, on_device: true, detail: 'Apple' },
      update: { state: 'current' }, contexts: [],
    }),
    permissions: () => perms ?? { mic: 'granted', speech: 'granted', accessibility: 'granted', all_granted: true, not_installed: false },
    request_permission: () => ({ mic: 'granted', speech: 'granted', accessibility: 'granted', all_granted: true, not_installed: false }),
    provider_status: () => provider ?? {
      verified: { claude: true }, claude: { installed: true, logged_in: true, detail: 'ok' }, codex: { installed: false, logged_in: false, detail: '' },
      anthropicKey: false, openaiKey: false, accessibility: true,
    },
    speech_status: () => ({ engine: 'local', ready: true }),
    save_settings: ({ new: n }) => { saved = { ...n }; return saved; },
    find_installers: () => [],
  };

  const html = readFileSync(new URL('index.html', UI), 'utf8').replace(/<script src="app\.js"><\/script>/, '');
  const dom = new JSDOM(html, { url: 'http://localhost/index.html', runScripts: 'outside-only', pretendToBeVisual: true });
  const w = dom.window;
  open.push(w);
  // canvas drawing (the waves) isn't part of what's tested
  w.HTMLCanvasElement.prototype.getContext = () => new Proxy({}, { get: () => () => ({ addColorStop() {} }) });
  w.matchMedia = () => ({ matches: false, addEventListener() {} });
  w.confirm = () => true;
  w.__TAURI__ = {
    core: { invoke: async (cmd, args) => { calls.push([cmd, args]); return backend[cmd] ? backend[cmd](args) : null; } },
    event: { listen: async (ev, fn) => { (handlers[ev] ||= []).push(fn); return () => {}; } },
  };
  w.addEventListener('error', e => errors.push(String(e.error?.message || e.message)));
  const origReport = backend.ui_report;
  backend.ui_report = a => { if (a?.data?.error) errors.push(a.data.error); return origReport?.(a); };
  w.eval(readFileSync(new URL('app.js', UI), 'utf8'));
  const tick = (ms = 0) => new Promise(r => setTimeout(r, ms));
  await tick(50);
  const emit = (ev, payload) => (handlers[ev] || []).forEach(fn => fn({ payload }));
  const $ = s => w.document.querySelector(s);
  return { w, $, calls, errors, emit, tick, saved: () => saved };
}

test('a fresh install walks through setup and finishes', async () => {
  const ui = await boot();
  const { $, emit, tick, errors } = ui;
  assert.ok(!$('#onboard').classList.contains('hidden'), 'setup did not open on a fresh install');
  assert.equal($('#obBody h1').textContent, 'Meet Murmur');

  $('#obNext').click(); await tick(20);
  assert.equal($('#obBody h1').textContent, 'Give it a try');

  // the first dictation lands while setup is on "Give it a try"
  for (const phase of ['listening', 'transcribing', 'rewriting', 'done']) emit('phase', { phase, text: 'Hello there', hands_free: false });
  await tick(20);
  assert.deepEqual(errors, [], 'the setup window threw while handling the dictation');
  assert.equal($('#obBody h1').textContent, 'Beautiful.', 'setup did not notice the first dictation');

  $('#obNext').click(); await tick(20);
  assert.ok($('#onboard').classList.contains('hidden'), 'setup did not close');
  assert.equal(ui.saved().onboarded, true, 'finishing setup was not saved, so it would show again');
  assert.deepEqual(errors, []);
});

test('setup asks for missing permissions and an AI connection, in order', async () => {
  const ui = await boot({
    perms: { mic: 'not_asked', speech: 'granted', accessibility: 'not_asked', all_granted: false, not_installed: false },
    provider: { verified: {}, claude: { installed: false, logged_in: false, detail: '' }, codex: { installed: false, logged_in: false, detail: '' }, anthropicKey: false, openaiKey: false, accessibility: false },
  });
  const { $, tick, errors } = ui;
  const titles = [];
  for (let i = 0; i < 4; i++) {
    titles.push($('#obBody h1').textContent);
    $('#obNext').click(); await tick(20);
  }
  assert.deepEqual(titles, ['Meet Murmur', 'A few permissions', 'Connect your AI', 'Give it a try']);
  assert.ok($('#onboard').classList.contains('hidden'));
  assert.deepEqual(errors, []);
});

test('dictations after setup do not throw in the settings window', async () => {
  const ui = await boot({ settings: { onboarded: true }, history: [{ ts: Date.now(), raw: 'a', text: 'A', provider: 'claude', seconds: 1, ms: 300 }] });
  const { $, emit, tick, errors } = ui;
  assert.ok($('#onboard').classList.contains('hidden'));
  for (const phase of ['listening', 'transcribing', 'done', 'idle']) emit('phase', { phase });
  await tick(20);
  assert.deepEqual(errors, []);
});

test('a reinstall with everything still set up skips setup', async () => {
  const ui = await boot({ history: [{ ts: Date.now(), raw: 'a', text: 'A', provider: 'claude', seconds: 1, ms: 300 }] });
  assert.ok(ui.$('#onboard').classList.contains('hidden'));
  assert.equal(ui.saved().onboarded, true);
});
