// The dictation pill: loads the real ui/overlay.html + ui/overlay.js in jsdom with a fake Tauri bridge.
import { test, afterEach } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { JSDOM } from 'jsdom';

const UI = new URL('../../ui/', import.meta.url);
const open = [];
afterEach(() => { while (open.length) open.pop().close(); });

function boot() {
  const calls = [], sent = [], handlers = {}, reports = [];
  const html = readFileSync(new URL('overlay.html', UI), 'utf8').replace(/<script src="overlay\.js"><\/script>/, '');
  const w = new JSDOM(html, { url: 'http://localhost/overlay.html', runScripts: 'outside-only', pretendToBeVisual: true }).window;
  open.push(w);
  w.HTMLCanvasElement.prototype.getContext = () => new Proxy({}, { get: () => () => ({ addColorStop() {} }) });
  // a clock the test controls, for the double-click guard
  let now = 1000;
  w.performance.now = () => now;
  w.__TAURI__ = {
    core: { invoke: async (cmd, args) => { calls.push(cmd); sent.push([cmd, args]); if (cmd === 'ui_report') reports.push(args); } },
    event: { listen: async (ev, fn) => { handlers[ev] = fn; } },
  };
  w.eval(readFileSync(new URL('overlay.js', UI), 'utf8'));
  const $ = s => w.document.querySelector(s);
  return {
    w, $,
    reports: () => reports,
    sent: cmd => sent.filter(([c]) => c === cmd).map(([, a]) => a),
    down: sel => $(sel).dispatchEvent(new w.MouseEvent('pointerdown', { bubbles: true, cancelable: true })),
    emit: (ev, payload) => handlers[ev]({ payload }),
    phase: (phase, extra = {}) => handlers.phase({ payload: { phase, ...extra } }),
    wait: ms => { now += ms; },
    stops: () => calls.filter(c => c === 'stop_dictation').length,
    press: (button = 0) => $('#stop').dispatchEvent(new w.MouseEvent('pointerdown', { button, bubbles: true, cancelable: true })),
    // what a real mouse also sends after pointerdown
    click: () => $('#stop').dispatchEvent(new w.MouseEvent('click', { detail: 1, bubbles: true })),
  };
}

test('the stop button is there in every active phase, and one press stops', () => {
  for (const phase of ['listening', 'transcribing', 'rewriting', 'researching']) {
    const ui = boot();
    ui.phase(phase);
    assert.ok(ui.$('#row #stop'), `no stop button while ${phase}`);
    assert.equal(ui.$('#row').lastElementChild.id, 'stop');
    assert.equal(ui.$('#stop').disabled, false);
    assert.equal(ui.$('#stop').getAttribute('aria-label'), phase === 'listening' ? 'Stop' : 'Cancel');
    ui.press(); ui.click();
    assert.equal(ui.stops(), 1);
  }
  const ui = boot();
  ui.phase('listening');
  ui.press(2);
  assert.equal(ui.stops(), 0, 'right button does nothing');
  ui.phase('done', { text: 'hi' });
  assert.equal(ui.$('#stop'), null);
});

test('a double click, or a click as the take ends by itself, does not cancel the transcription', () => {
  const ui = boot();
  ui.phase('listening');
  ui.press(); ui.click();
  ui.phase('transcribing');
  ui.wait(150); ui.press(); ui.click();
  assert.equal(ui.stops(), 1);
  ui.wait(700); ui.press();
  assert.equal(ui.stops(), 2, 'a later press cancels');

  const auto = boot();
  auto.phase('listening');
  auto.phase('transcribing');
  auto.press();
  assert.equal(auto.stops(), 0);
  // released long after it was pressed: the click that follows must not count either
  auto.wait(700); auto.click();
  assert.equal(auto.stops(), 0);
  auto.press();
  assert.equal(auto.stops(), 1);
});

test('the quiet ring fills while listening and resets', () => {
  const ui = boot();
  ui.phase('listening');
  const ring = () => [ui.$('#stop circle').style.strokeDashoffset, ui.$('#stop circle').style.opacity];
  assert.deepEqual(ring(), ['100', '0']);
  ui.emit('quiet', 0.25);
  assert.deepEqual(ring(), ['75', '0.9']);
  ui.phase('listening', { hands_free: true });
  assert.deepEqual(ring(), ['75', '0.9'], 'a repeated listening phase keeps it');
  ui.emit('quiet', 7);
  assert.equal(ring()[0], '0');
  ui.emit('quiet', 0);
  assert.deepEqual(ring(), ['100', '0']);
  ui.emit('quiet', 0.5);
  ui.phase('transcribing');
  assert.deepEqual(ring(), ['100', '0']);
  ui.emit('quiet', 0.9);
  assert.deepEqual(ring(), ['100', '0'], 'ignored outside listening');
});

test('the listening pill says where the text goes, escaped, and only then', () => {
  const ui = boot();
  ui.phase('listening');
  assert.equal(ui.$('.app'), null);
  const narrow = parseInt(ui.$('#pill').style.getPropertyValue('--w'), 10);
  ui.phase('listening', { detail: 'Email · Mail' });
  assert.equal(ui.$('.app').textContent, 'Email · Mail');
  assert.ok(parseInt(ui.$('#pill').style.getPropertyValue('--w'), 10) > narrow, 'the pill grows to keep the waves and timer clear');
  assert.equal(ui.$('.app').nextElementSibling.id, 'timer');
  ui.phase('listening', { detail: 'Chat · <img src=x onerror=1> "a very long window title that goes on and on and on"' });
  assert.equal(ui.$('#row img'), null);
  assert.match(ui.$('.app').textContent, /<img src=x/);
  assert.ok(parseInt(ui.$('#pill').style.getPropertyValue('--w'), 10) <= 420);
  ui.phase('transcribing');
  assert.equal(ui.$('.app'), null);
});

test('nothing dictated (or shown in the pill) reaches the log through ui_report', async () => {
  const ui = boot();
  const phases = ['listening', 'transcribing', 'rewriting', 'done', 'error', 'idle'];
  // each phase's report runs 700 ms after it is shown
  for (const phase of phases) ui.phase(phase, { text: 'zebra secret words', detail: 'quokka detail' });
  await new Promise(r => setTimeout(r, 900));
  const reports = ui.reports();
  assert.deepEqual(reports.map(r => r.data.phase), phases);
  assert.ok(reports.every(r => r.data.chars === 'zebra secret words'.length));
  assert.doesNotMatch(JSON.stringify(reports), /zebra|secret|quokka/);
});

test('the waves keep drawing in every listening state, with and without an app label', () => {
  const ui = boot(), bad = [];
  let frames = [], drawn = 0;
  // a real canvas throws on NaN, and that would end the animation loop
  ui.w.HTMLCanvasElement.prototype.getContext = () => new Proxy({}, { get: (_, k) => (...a) => {
    if (k === 'createLinearGradient') { drawn++; if (!a.every(Number.isFinite)) bad.push(a); }
    return { addColorStop() {} };
  } });
  ui.w.requestAnimationFrame = fn => frames.push(fn);
  ui.w.eval(`(() => { ${readFileSync(new URL('overlay.js', UI), 'utf8')} })()`);
  for (const p of [{}, { hands_free: true }, { hands_free: true, detail: 'Email · Mail' }]) {
    ui.phase('listening', p);
    for (let i = 1; i < 20; i++) { const f = frames; frames = []; f.forEach(fn => fn(1000 + i * 16)); }
  }
  assert.ok(drawn > 0, 'nothing was drawn');
  assert.deepEqual(bad, []);
});

test('the animation loop stops once the pill is hidden and restarts the moment it is needed', () => {
  const ui = boot();
  let frames = [], drawn = 0;
  ui.w.HTMLCanvasElement.prototype.getContext = () => new Proxy({}, { get: (_, k) => (...a) => { if (k === 'createLinearGradient') drawn++; return { addColorStop() {} }; } });
  ui.w.requestAnimationFrame = fn => frames.push(fn);
  ui.w.eval(`(() => { ${readFileSync(new URL('overlay.js', UI), 'utf8')} })()`);
  let at = 1000;
  const run = n => { for (let i = 0; i < n && frames.length; i++) { const f = frames; frames = []; at += 16; f.forEach(fn => fn(at)); } };
  // nothing on screen: a few frames to settle, then no more callbacks are asked for
  run(120);
  assert.equal(frames.length, 0, 'a hidden pill must not keep the page redrawing');
  // levels arriving for a hidden pill don't wake it either
  ui.emit('level', 0.8); ui.emit('quiet', 0.5);
  assert.equal(frames.length, 0);
  // a take starts: the very next frame draws the waves
  ui.phase('listening', { hands_free: true });
  assert.ok(frames.length > 0, 'listening must restart the loop at once');
  drawn = 0; run(30);
  assert.ok(drawn > 0, 'waves drawn right after the restart');
  // ...through every phase, until the result has faded out
  ui.phase('transcribing'); run(30); assert.ok(frames.length > 0, 'still animating while transcribing');
  ui.phase('rewriting', { detail: 'Claude' }); run(30); assert.ok(frames.length > 0);
  ui.phase('done', { text: 'hi' }); run(300);
  assert.equal(frames.length, 0, 'stops after the pill has settled');
  // and again for the next take
  ui.phase('listening'); assert.ok(frames.length > 0);
  drawn = 0; run(10); assert.ok(drawn > 0);
  ui.phase('error', { detail: 'x' }); run(300); assert.equal(frames.length, 0);
});

test('the Research button shows only when offered, toggles, and keeps its state', () => {
  const ui = boot();
  ui.phase('listening', { research: null });
  assert.equal(ui.$('#research'), null);
  ui.phase('listening', { research: false, detail: 'Prompt · Claude' });
  assert.equal(ui.$('#research').getAttribute('aria-pressed'), 'false');
  assert.equal(ui.$('.app').nextElementSibling.id, 'timer', 'the waves still end at the timer');
  ui.down('#research');
  assert.equal(ui.$('#research').getAttribute('aria-pressed'), 'true');
  ui.phase('listening', { research: true, hands_free: true });
  assert.equal(ui.$('#research').getAttribute('aria-pressed'), 'true');
  ui.down('#research');
  assert.deepEqual(ui.sent('set_research').map(a => a.on), [true, false]);
  assert.equal(ui.stops(), 0);
  assert.ok(parseInt(ui.$('#pill').style.getPropertyValue('--w'), 10) <= 500);
});

test('Skip pastes without research and does not cancel', () => {
  const ui = boot();
  ui.phase('rewriting', { detail: 'prompt:Claude, using 2 earlier prompts' });
  assert.match(ui.$('#row').textContent, /Writing prompt.*with Claude, using 2 earlier prompts/);
  ui.phase('researching');
  ui.down('#skip');
  assert.equal(ui.sent('skip_research').length, 1);
  assert.equal(ui.$('#skip').disabled, true);
  assert.equal(ui.stops(), 0);
});
