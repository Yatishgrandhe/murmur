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
async function boot({ settings = {}, history = [], perms, provider, micAnswer = 'granted' } = {}) {
  const calls = [];
  const handlers = {};
  const errors = [];
  let saved = {
    shortcut: 'Alt+Space', provider: 'claude', style: 'clean', custom_prompt: '', language: 'en', claude_model: 'haiku', codex_model: '',
    anthropic_model: 'claude-haiku-5-5', openai_model: 'gpt-5-mini', voice: 'local', app_styles: true, voice_edit: true, context_styles: {},
    auto_update: true, dictionary: [], restore_clipboard: false, wake_word: false, wake_phrase: 'Hey Murmur', sounds: true,
    end_pause_ms: 3000, prompt_questions: true, link_context: true, research: 'button', onboarded: false, last_version: '', ...settings,
  };
  const backend = {
    get_state: () => ({
      settings: saved, history, platform: 'macos', vibrancy: false, defaultShortcut: 'Alt+Space', launchAtLogin: false, version: '0.0.0-test',
      speech: { engine: 'local', ready: true, can_request: false, on_device: true, detail: 'bundled model' },
      systemSpeech: { engine: 'apple', ready: true, can_request: false, on_device: true, detail: 'Apple' },
      update: { state: 'current' }, contexts: [],
    }),
    permissions: () => perms ?? { mic: 'granted', speech: 'granted', accessibility: 'granted', all_granted: true, not_installed: false },
    request_permission: ({ which } = {}) => which === 'mic'
      ? { ...(perms ?? {}), mic: micAnswer, speech: 'granted', accessibility: perms?.accessibility ?? 'granted', all_granted: micAnswer === 'granted', not_installed: false }
      : { mic: 'granted', speech: 'granted', accessibility: 'granted', all_granted: true, not_installed: false },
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
  assert.equal($('#obBody h1').textContent, 'Wake word');
  assert.equal(ui.saved().wake_word, false, 'the wake word is off unless the user turns it on');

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
  for (let i = 0; i < 5; i++) {
    titles.push($('#obBody h1').textContent);
    $('#obNext').click(); await tick(20);
  }
  assert.deepEqual(titles, ['Meet Murmur', 'A few permissions', 'Connect your AI', 'Wake word', 'Give it a try']);
  assert.ok($('#onboard').classList.contains('hidden'));
  assert.deepEqual(errors, []);
});

test('dictations after setup do not throw in the settings window', async () => {
  const ui = await boot({ settings: { onboarded: true }, history: [{ ts: Date.now(), raw: 'a', text: 'A', provider: 'claude', seconds: 1, ms: 300 }] });
  const { $, emit, tick, errors } = ui;
  assert.ok($('#onboard').classList.contains('hidden'));
  for (const phase of ['listening', 'transcribing', 'done', 'error', 'idle']) emit('phase', { phase, text: 'zebra secret words', detail: 'quokka detail' });
  await tick(20);
  assert.deepEqual(errors, []);
  const reports = ui.calls.filter(([c]) => c === 'ui_report');
  assert.ok(reports.length >= 5);
  assert.doesNotMatch(JSON.stringify(reports), /zebra|secret|quokka/, 'dictated text would end up in murmur.log');
});

test('a reinstall with everything still set up skips setup', async () => {
  const ui = await boot({ history: [{ ts: Date.now(), raw: 'a', text: 'A', provider: 'claude', seconds: 1, ms: 300 }] });
  assert.ok(ui.$('#onboard').classList.contains('hidden'));
  assert.equal(ui.saved().onboarded, true);
});

async function toWakeStep(ui) {
  ui.$('#obNext').click(); await ui.tick(20);
  assert.equal(ui.$('#obBody h1').textContent, 'Wake word');
}

test('setup offers the wake word with a clear on/off choice and says how the mic is used', async () => {
  const ui = await boot();
  await toWakeStep(ui);
  const { $, tick, errors } = ui;
  const text = $('#obBody').textContent;
  assert.match(text, /Hey Murmur/);
  assert.match(text, /microphone stays on/);
  assert.match(text, /nothing is recorded, saved or sent anywhere/);
  assert.ok($('[data-wake="on"]') && $('[data-wake="off"]'), 'both choices are shown');
  assert.ok($('[data-wake="off"]').classList.contains('on'), 'off is the default');

  $('[data-wake="on"]').click(); await tick(20);
  assert.equal(ui.saved().wake_word, true);
  assert.ok($('[data-wake="on"]').classList.contains('on'));
  $('[data-wake="off"]').click(); await tick(20);
  assert.equal(ui.saved().wake_word, false, 'Not now turns it back off');
  assert.deepEqual(errors, []);
});

test('the wake word asks for the microphone only when chosen, and stays off if refused', async () => {
  const perms = { mic: 'not_asked', speech: 'granted', accessibility: 'granted', all_granted: false, not_installed: false };
  // granted at the prompt
  let ui = await boot({ perms, micAnswer: 'granted', settings: {} });
  // the permissions step comes first; skip it without asking for anything
  ui.$('#obNext').click(); await ui.tick(20);
  assert.equal(ui.$('#obBody h1').textContent, 'A few permissions');
  assert.ok(!ui.calls.some(([c, a]) => c === 'request_permission' && a?.which === 'mic'), 'nothing is requested before the user asks');
  await toWakeStep(ui);
  ui.$('[data-wake="on"]').click(); await ui.tick(20);
  assert.ok(ui.calls.some(([c, a]) => c === 'request_permission' && a?.which === 'mic'), 'choosing the wake word asks for the mic');
  assert.equal(ui.saved().wake_word, true);

  // refused at the prompt: stays off, and the step explains what to do
  ui = await boot({ perms, micAnswer: 'denied' });
  ui.$('#obNext').click(); await ui.tick(20);
  await toWakeStep(ui);
  ui.$('[data-wake="on"]').click(); await ui.tick(20);
  assert.equal(ui.saved().wake_word, false, 'no microphone, no wake word');
  assert.match(ui.$('#wakeNote').textContent, /Privacy & Security › Microphone/);
  ui.$('#obNext').click(); await ui.tick(20);
  assert.equal(ui.$('#obBody h1').textContent, 'Give it a try', 'setup carries on');
  assert.deepEqual(ui.errors, []);
});

test('the settings toggle also checks the microphone before turning the wake word on', async () => {
  const ui = await boot({
    settings: { onboarded: true }, history: [{ ts: Date.now(), raw: 'a', text: 'A', provider: 'claude', seconds: 1, ms: 300 }],
    perms: { mic: 'denied', speech: 'granted', accessibility: 'granted', all_granted: false, not_installed: false }, micAnswer: 'denied',
  });
  const box = ui.$('#wakeWord');
  box.checked = true; box.dispatchEvent(new ui.w.Event('change')); await ui.tick(20);
  assert.equal(box.checked, false, 'the switch flips back');
  assert.equal(ui.saved().wake_word, false);
  assert.ok(ui.calls.some(([c, a]) => c === 'request_permission' && a?.which === 'mic'), 'it points the user to the microphone setting');
  assert.deepEqual(ui.errors, []);
});

test('the update button is always visible and does the next step', async () => {
  const ui = await boot({ settings: { onboarded: true }, history: [{ ts: Date.now(), raw: 'a', text: 'A', provider: 'claude', seconds: 1, ms: 300 }] });
  const { $, tick, emit, calls, errors } = ui;
  // up to date: a real button, and the sidebar shows the version
  assert.equal($('#updAction').textContent, 'Check for Updates');
  assert.ok(!$('#updatesCard').classList.contains('hidden'));
  assert.equal($('#ver').textContent, 'v0.0.0-test');
  $('#updAction').click(); await tick(20);
  assert.ok(calls.some(([c]) => c === 'check_update'), 'the button checks for updates');
  // downloading: progress on the button and the chip
  emit('update', { state: 'downloading', version: '9.9.9', progress: 40 }); await tick(10);
  assert.equal($('#updAction').textContent, 'Downloading 40%');
  assert.ok($('#updAction').disabled && !$('#updBar').classList.contains('hidden'));
  // ready: the button and the highlighted chip both restart into the new version
  emit('update', { state: 'ready', version: '9.9.9' }); await tick(10);
  assert.equal($('#updAction').textContent, 'Restart to Update');
  // an open window holds the update back, so it says so
  assert.match($('#updStatus').textContent, /close this window/);
  assert.match($('#updText').textContent, /Close this window/);
  assert.ok($('#ver').classList.contains('ready') && $('#ver').textContent === 'Update to 9.9.9');
  $('#ver').click(); await tick(20);
  assert.ok(calls.some(([c]) => c === 'install_update'), 'the sidebar chip installs a ready update');
  assert.deepEqual(errors, []);
});

const pause = async ms => boot({ settings: { onboarded: true, end_pause_ms: ms }, history: [{ ts: Date.now(), raw: 'a', text: 'A', provider: 'claude', seconds: 1, ms: 300 }] });

test('the pause select offers 1.5 to 5 s and never goes blank for another saved value', async () => {
  for (const [saved, shown, label] of [[3000, '3000', '3 s'], [0, '3000', '3 s'], [1000, '1000', '1 s'], [2200, '2200', '2.2 s'], [8000, '8000', '8 s']]) {
    const ui = await pause(saved);
    const sel = ui.$('#endPause');
    assert.equal(sel.value, shown);
    assert.equal(sel.selectedOptions[0].textContent, label);
    const values = [...sel.options].map(o => +o.value);
    assert.deepEqual(values, [...values].sort((a, b) => a - b));
    for (const v of [1500, 2000, 3000, 4000, 5000]) assert.ok(values.includes(v));
    assert.equal(ui.$('[data-pause]').textContent, label);
  }
  const ui = await pause(1000);
  ui.$('#endPause').value = '4000'; ui.$('#endPause').dispatchEvent(new ui.w.Event('change')); await ui.tick(20);
  assert.equal(ui.saved().end_pause_ms, 4000);
  assert.equal(ui.$('#endPause').options.length, 5, 'the extra option goes away');
  assert.doesNotMatch(ui.w.document.body.textContent, /0\.7 s/);
});

test('linking and research settings save, and research says when the AI cannot search', async () => {
  const ui = await boot({ settings: { onboarded: true, provider: 'claude' } });
  assert.equal(ui.$('#linkContext').checked, true);
  assert.equal(ui.$('#research').value, 'button');
  assert.equal(ui.$('#research').disabled, false);
  ui.$('#research').value = 'auto'; ui.$('#research').dispatchEvent(new ui.w.Event('change')); await ui.tick(20);
  assert.equal(ui.saved().research, 'auto');
  ui.$('#linkContext').checked = false; ui.$('#linkContext').dispatchEvent(new ui.w.Event('change')); await ui.tick(20);
  assert.equal(ui.saved().link_context, false);
  const api = await boot({ settings: { onboarded: true, provider: 'openai' } });
  assert.equal(api.$('#research').disabled, true);
  assert.match(api.$('#researchNote').textContent, /Claude or ChatGPT plan/);
});

test('snippets are added, replaced under the same phrase, and deleted', async () => {
  const ui = await boot({ settings: { onboarded: true } });   // settings from before snippets existed
  const { $, tick } = ui;
  const add = async (say, text) => { $('#snipSay').value = say; $('#snipText').value = text; $('#snipAdd').click(); await tick(20); };
  assert.match($('#snips').textContent, /No snippets yet/);
  await add('my address', '1 Main St\n<b>Springfield</b>');
  assert.deepEqual(JSON.parse(JSON.stringify(ui.saved().snippets)), [{ say: 'my address', text: '1 Main St\n<b>Springfield</b>' }]);
  assert.equal($('#snips p').innerHTML, '1 Main St\n&lt;b&gt;Springfield&lt;/b&gt;', 'saved text is shown, not run as HTML');
  assert.equal($('#snipSay').value, '');
  await add('My address!', '2 Oak Ave');
  assert.equal(ui.saved().snippets.length, 1);
  await add('...', 'x'); await add('empty', '   ');
  assert.equal(ui.saved().snippets.length, 1, 'a phrase without words or a blank text is refused');
  $('[data-snip-edit]').click();
  assert.equal($('#snipText').value, '2 Oak Ave');
  $('[data-snip-del]').click(); await tick(20);
  assert.equal(ui.saved().snippets.length, 0);
});

test('history can be searched by what was said, written, or the app', async () => {
  const item = (raw, text, app, ts) => ({ ts, raw, text, app, provider: 'claude', seconds: 1, ms: 300 });
  const ui = await boot({ settings: { onboarded: true }, history: [item('um the budget', 'The budget is ready.', 'Slack', 2), item('see you friday', 'See you Friday!', 'Mail', 1)] });
  const { $, w } = ui;
  const find = q => { $('#histFind').value = q; $('#histFind').dispatchEvent(new w.Event('input')); return [...w.document.querySelectorAll('#history .item')].map(e => +e.dataset.ts); };
  assert.deepEqual(find('BUDGET'), [2]);
  assert.deepEqual(find('mail friday'), [1]);
  assert.deepEqual(find('um'), [2]);
  assert.deepEqual(find('budget friday'), []);
  assert.match($('#history').textContent, /No matches/);
  assert.deepEqual(find(''), [2, 1]);
});

test('write in another language and send by voice are saved', async () => {
  const ui = await boot({ settings: { onboarded: true, provider: 'off' } });
  const { $, w, tick } = ui;
  assert.equal($('#voiceSend').checked, false, 'pressing Return is off until chosen');
  $('#voiceSend').checked = true; $('#voiceSend').dispatchEvent(new w.Event('change')); await tick(20);
  assert.equal(ui.saved().voice_send, true);
  $('#writeIn').value = 'es'; $('#writeIn').dispatchEvent(new w.Event('change')); await tick(20);
  assert.equal(ui.saved().write_in, 'es');
  assert.match($('#writeInNote').textContent, /No rewrite/);
});

test('a hidden settings window does not refetch or re-render history until it is shown again', async () => {
  const item = (text, ts) => ({ ts, raw: text, text, provider: 'claude', seconds: 1, ms: 300 });
  const history = [item('first take', Date.now() - 60000)];
  const ui = await boot({ settings: { onboarded: true }, history });
  const { w, $, calls, emit, tick } = ui;
  const getStates = () => calls.filter(([cmd]) => cmd === 'get_state').length;
  // the page is hidden: the document reports it so, as a hidden window does
  let hidden = true;
  Object.defineProperty(w.document, 'hidden', { configurable: true, get: () => hidden });
  Object.defineProperty(w.document, 'visibilityState', { configurable: true, get: () => (hidden ? 'hidden' : 'visible') });

  const before = getStates();
  history.push(item('dictated while hidden', Date.now()));
  emit('history-changed'); await tick(20);
  assert.equal(getStates(), before, 'a hidden page fetched the state');
  assert.ok(!$('#history').textContent.includes('dictated while hidden'), 'a hidden page re-rendered history');

  // shown again: the stale list is refreshed once
  hidden = false;
  w.document.dispatchEvent(new w.Event('visibilitychange')); await tick(20);
  assert.equal(getStates(), before + 1, 'showing the page should fetch the state once');
  assert.ok($('#history').textContent.includes('dictated while hidden'), 'the new item is not shown after the page is shown');

  // visible: a change refreshes at once
  history.push(item('dictated while visible', Date.now()));
  emit('history-changed'); await tick(20);
  assert.equal(getStates(), before + 2);
  assert.ok($('#history').textContent.includes('dictated while visible'));
});
