const pill = document.getElementById('pill');
const row = document.getElementById('row');
const aura = document.getElementById('aura');
const canvas = document.getElementById('wave');
const PASTE_KEY = navigator.userAgent.includes('Windows') ? 'Ctrl+V' : '⌘V';
const ctx = canvas.getContext('2d');

let target = 0, level = 0, vel = 0, energy = 0;   // voice level (spring-smoothed)
let mode = 'idle';                                  // drives the wave look
let startedAt = 0, timerEl = null, hideTimer = null, handsFree = false;
let gen = 0;                                        // bumped on every render; stale timers check it and bail

const setW = w => pill.style.setProperty('--w', w + 'px');
// stop control: ends listening now (what was said is still written), or abandons transcribing/rewriting.
// One element for the whole take, moved into each active phase's row.
const stopBtn = document.createElement('button');
stopBtn.type = 'button'; stopBtn.className = 'stop'; stopBtn.id = 'stop';
stopBtn.innerHTML = '<svg viewBox="0 0 32 32" aria-hidden="true"><circle cx="16" cy="16" r="15" pathLength="100"/></svg><span></span>';
const ring = stopBtn.querySelector('circle');
// presses before this time are ignored: a double click, or a click meant for "stop listening" that
// lands just after the take ended by itself, must not cancel the transcription that follows
let stopBlockedUntil = 0;
const blockStop = ms => { stopBlockedUntil = Math.max(stopBlockedUntil, performance.now() + ms); };
function pressStop(e) {
  e.preventDefault(); e.stopPropagation();
  if (e.button > 0 || performance.now() < stopBlockedUntil) return;
  blockStop(600);
  stopBtn.disabled = true;
  T?.core.invoke('stop_dictation').catch(() => { stopBtn.disabled = false; });
}
// pointerdown: the first press counts, even though this window never takes focus
stopBtn.addEventListener('pointerdown', pressStop);
stopBtn.onclick = e => { if (!e.detail) pressStop(e); };   // keyboard / assistive tech only
function addStop(label) {
  stopBtn.disabled = false;
  stopBtn.title = label === 'Stop' ? 'Stop (Esc cancels)' : 'Cancel (Esc)';
  stopBtn.setAttribute('aria-label', label);
  row.appendChild(stopBtn);
}
// Prompt Mode's Research button (on/off while listening) and the Skip button while it searches.
// The app is told the state asked for, not "toggle", so a repeated press can't leave the two out of step.
const pressable = (btn, act) => {
  btn.type = 'button'; btn.className = 'chip fade-in';
  btn.addEventListener('pointerdown', e => { e.preventDefault(); e.stopPropagation(); if (!e.button) act(); });
  btn.onclick = e => { if (!e.detail) act(); };          // keyboard / assistive tech only
  return btn;
};
function addResearch(on) {
  const b = pressable(document.createElement('button'), () => { on = !on; paint(); T?.core.invoke('set_research', { on }).catch(() => { on = !on; paint(); }); });
  const paint = () => { b.setAttribute('aria-pressed', on); b.title = on ? 'Will search the web first and add the findings' : 'Search the web first and add the findings to the prompt'; };
  b.id = 'research';
  b.innerHTML = '<svg viewBox="0 0 16 16" aria-hidden="true"><circle cx="7" cy="7" r="4.2"/><path d="m10.2 10.2 3.3 3.3"/></svg>Research';
  paint(); row.appendChild(b);
}
function addSkip() {
  const b = pressable(document.createElement('button'), () => { b.disabled = true; T?.core.invoke('skip_research').catch(() => { b.disabled = false; }); });
  b.id = 'skip'; b.textContent = 'Skip'; b.title = 'Paste the prompt without research';
  row.appendChild(b);
}
// 0..1: how much of the quiet pause has passed (0 while speaking); at 1 the take ends by itself
function setQuiet(q) {
  const f = Number.isFinite(q) ? Math.min(1, Math.max(0, q)) : 0;
  ring.style.strokeDashoffset = String(100 - f * 100);
  ring.style.opacity = f > 0 ? '.9' : '0';
}
const esc = s => s.replace(/[&<>"]/g, c => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}[c]));

// Width the pill needs for the row's current content. The row is temporarily sized to max-content so
// its natural width (content + 18px side padding) is measured. offsetWidth is layout-only, so it is not
// skewed by the pill's hidden-state scale transform (getBoundingClientRect would be).
const MIN_W = 150, MAX_W = 420, WIDE_W = 500;   // WIDE_W: with the Research button, or the linked prompts, in the row
function fitWidth(max = MAX_W) {
  row.style.width = 'max-content';
  const need = row.offsetWidth;
  row.style.width = '';
  return Math.min(max, Math.max(MIN_W, need));
}

function show(width) {
  clearTimeout(hideTimer);
  pill.classList.remove('hide');
  setW(width);
  const g = gen;
  requestAnimationFrame(() => { if (g === gen) pill.classList.add('show'); });
}
function hide(after = 0) {
  clearTimeout(hideTimer);
  const g = gen;
  hideTimer = setTimeout(() => {
    if (g !== gen) return;                          // a newer render owns the pill now
    pill.classList.add('hide'); pill.classList.remove('show');
    aura.className = 'aura'; mode = 'idle'; setW(56);
  }, after);
}

const sparkSVG = `<svg class="spark" viewBox="0 0 24 24"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="rgb(80,220,255)"/><stop offset=".5" stop-color="rgb(150,110,255)"/><stop offset="1" stop-color="rgb(255,90,190)"/></linearGradient></defs><path fill="url(#g)" d="M12 1.5c.5 4.6 2.4 8.3 9 10.5-6.6 2.2-8.5 5.9-9 10.5-.5-4.6-2.4-8.3-9-10.5 6.6-2.2 8.5-5.9 9-10.5Z"/></svg>`;

function render(p) {
  gen++;
  wake();
  row.classList.remove('shake');
  if (p.phase !== 'listening') setQuiet(0);
  if (mode === 'listen' && (p.phase === 'transcribing' || p.phase === 'rewriting' || p.phase === 'researching')) blockStop(500);
  switch (p.phase) {
    case 'listening': {
      const fresh = mode !== 'listen';
      mode = 'listen';
      if (fresh) { startedAt = performance.now(); stopBlockedUntil = 0; setQuiet(0); }
      const app = (p.detail || '').trim();   // where the text will go, e.g. "Email · Mail"
      handsFree = !!p.hands_free;
      // hands-free gets a small lock glyph next to the rec dot; the waves start after it (never underneath)
      row.innerHTML = `<span class="rec"></span>${handsFree ? '<svg class="lock fade-in" viewBox="0 0 16 16" aria-label="Hands-free"><rect x="3.5" y="7" width="9" height="7" rx="2" fill="currentColor"/><path d="M5.5 7V5a2.5 2.5 0 0 1 5 0v2" fill="none" stroke="currentColor" stroke-width="1.6"/></svg>' : ''}${app ? `<span class="app fade-in" title="${esc(app)}">${esc(app)}</span>` : ''}<span class="timer" id="timer">0:00</span>`;
      timerEl = document.getElementById('timer');
      const research = typeof p.research === 'boolean';
      if (research) addResearch(p.research);
      addStop('Stop');
      canvas.style.opacity = 1;
      aura.className = 'aura on';
      // the pill grows by the app label's width, so the waves and timer keep their room
      const label = row.querySelector('.app');
      const extra = label ? Math.min(130, label.offsetWidth || Math.ceil(app.length * 6)) + 10 : 0;
      show(Math.min(research ? WIDE_W : MAX_W, (handsFree ? 286 : 270) + extra + (research ? 98 : 0)));
      break;
    }
    case 'transcribing':
      mode = 'think'; target = 0;
      canvas.style.opacity = .55;
      row.innerHTML = `<span class="orb"></span><span class="label shimmer fade-in">Transcribing</span>`;
      addStop('Cancel');
      aura.className = 'aura on';
      show(fitWidth());
      break;
    case 'rewriting':
      mode = 'think';
      canvas.style.opacity = .35;
      const d = p.detail || '', kind = d.startsWith('prompt:') ? 'prompt' : d.startsWith('edit:') ? 'edit' : '';
      const who = kind ? d.slice(kind.length + 1) : (d || 'AI');
      const what = kind === 'prompt' ? 'Writing prompt' : kind === 'edit' ? 'Editing selection' : 'Polishing';
      row.innerHTML = `${sparkSVG}<span class="label shimmer fade-in">${what}</span><span class="sub fade-in">with ${esc(who)}</span>`;
      addStop('Cancel');
      show(fitWidth(WIDE_W));
      break;
    case 'researching':
      mode = 'think';
      canvas.style.opacity = .35;
      row.innerHTML = `${sparkSVG}<span class="label shimmer fade-in">Researching</span><span class="sub fade-in">prompt is ready</span>`;
      addSkip();
      addStop('Cancel');
      show(fitWidth());
      break;
    case 'done': {
      mode = 'idle'; canvas.style.opacity = 0;
      const t = (p.text || '').replace(/\s+/g, ' ').trim();
      const short = t.length > 46 ? t.slice(0, 44) + '…' : t;
      const copied = p.detail === 'copied', warn = p.detail && !copied;
      row.innerHTML = `<span class="check"><svg viewBox="0 0 14 14"><path d="M3 7.4 5.9 10 11 4" fill="none" stroke="white" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/></svg></span>` +
        (warn ? `<span class="preview warn fade-in">${esc(p.detail)}</span>` : `<span class="preview fade-in">${esc(short)}</span>`) +
        (copied ? `<span class="tag fade-in">${PASTE_KEY} to paste</span>` : '');
      aura.className = 'aura on ok';
      // never collapse to just the checkmark: at least wide enough for the text preview
      show(Math.max(fitWidth(), Math.min(MAX_W, 84 + (copied ? 104 : 0) + (warn ? Math.min(p.detail.length, 48) : short.length) * 7)));
      hide(warn ? 4200 : copied ? 5500 : 1500);
      break;
    }
    case 'error':
      mode = 'idle'; canvas.style.opacity = 0;
      row.innerHTML = `<span class="bang">!</span><span class="preview fade-in">${esc(p.detail || 'Something went wrong')}</span>`;
      aura.className = 'aura on err';
      show(fitWidth());
      void row.offsetWidth; row.classList.add('shake');
      hide(4200);
      break;
    default: // idle
      if (p.detail) {
        mode = 'idle'; canvas.style.opacity = 0;
        row.innerHTML = `<span class="preview sub fade-in" style="text-align:center">${esc(p.detail)}</span>`;
        aura.className = 'aura';
        show(fitWidth());
        hide(1100);
      } else hide();
  }
}

// ── the waves: layered, glowing sine ribbons attenuated at the edges ──
function resize() {
  const r = pill.getBoundingClientRect(), d = devicePixelRatio || 1;
  if (canvas.width !== Math.round(r.width * d)) { canvas.width = Math.round(r.width * d); canvas.height = Math.round(r.height * d); }
}
const ribbons = [
  { c: 'var(--c1)', rgb: [80,220,255],  f: 1.6, s: 2.3, a: 1.0,  p: 0 },
  { c: 'var(--c2)', rgb: [150,110,255], f: 2.2, s: -1.7, a: .85, p: 1.7 },
  { c: 'var(--c3)', rgb: [255,90,190],  f: 1.15, s: 1.3, a: .7, p: 3.1 },
  { c: 'w',         rgb: [255,255,255], f: 2.8, s: -2.9, a: .35, p: 4.4 },
];
let t0 = performance.now(), looping = false;
// The page only redraws while something is showing. A transparent window that is always "on screen"
// would otherwise run this loop (layout + canvas + style writes) 60 times a second, all day.
// Every change of what the pill shows goes through render(), which calls wake().
function wake() {
  if (looping) return;
  looping = true; t0 = performance.now();
  requestAnimationFrame(frame);
}
function frame(now) {
  const dt = Math.min(.05, (now - t0) / 1000); t0 = now;
  // critically-damped-ish spring toward the mic level
  const k = 220, damp = 22;
  vel += ((target - level) * k - vel * damp) * dt;
  level = Math.max(0, level + vel * dt);
  energy += ((mode === 'listen' ? 1 : mode === 'think' ? .35 : 0) - energy) * Math.min(1, dt * 6);
  aura.style.setProperty('--lvl', (level * energy).toFixed(3));

  if (timerEl && mode === 'listen') {
    const s = Math.floor((now - startedAt) / 1000);
    timerEl.textContent = `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
  }

  resize();
  const W = canvas.width, H = canvas.height, d = devicePixelRatio || 1;
  ctx.clearRect(0, 0, W, H);
  if (energy > .01) {
    const time = now / 1000;
    // while listening the waves run between what's left of the timer (dot, lock, app) and the timer
    const lead = mode === 'listen' ? timerEl?.previousElementSibling : null;
    // (by rectangle: the lock is an SVG, which has no offsetLeft, and NaN here would end this loop)
    const px = lead ? pill.getBoundingClientRect().left : 0;
    const left = lead ? (lead.getBoundingClientRect().right - px + 5) * d : 0;
    const right = lead ? Math.max(0, W - (timerEl.getBoundingClientRect().left - px - 6) * d) : 0;
    const span = Math.max(0, W - left - right);
    const amp = (mode === 'think' ? .10 + .06 * Math.sin(time * 3) : .08 + level * .92) * energy;
    ctx.globalCompositeOperation = 'lighter';
    for (const r of ribbons) {
      const grad = ctx.createLinearGradient(left, 0, left + span, 0);
      const [R, G, B] = r.rgb;
      grad.addColorStop(0, `rgba(${R},${G},${B},0)`);
      grad.addColorStop(.5, `rgba(${R},${G},${B},${.9 * r.a})`);
      grad.addColorStop(1, `rgba(${R},${G},${B},0)`);
      ctx.beginPath();
      for (let i = 0; i <= 96; i++) {
        const u = i / 96, x = left + u * span;
        const xn = (u - .5) * 4;                              // -2..2
        const att = Math.pow(4 / (4 + Math.pow(xn, 4)), 2);  // soft edges
        const y = H / 2 + Math.sin(xn * r.f * Math.PI + time * r.s * (mode === 'think' ? 2.4 : 3.2) + r.p) * att * amp * H * .42 * r.a;
        i ? ctx.lineTo(x, y) : ctx.moveTo(x, y);
      }
      // mirror back for a filled ribbon
      for (let i = 96; i >= 0; i--) {
        const u = i / 96, x = left + u * span, xn = (u - .5) * 4;
        const att = Math.pow(4 / (4 + Math.pow(xn, 4)), 2);
        const y = H / 2 - Math.sin(xn * r.f * Math.PI + time * r.s * (mode === 'think' ? 2.4 : 3.2) + r.p) * att * amp * H * .16 * r.a;
        ctx.lineTo(x, y);
      }
      ctx.closePath();
      ctx.fillStyle = grad;
      ctx.shadowColor = `rgba(${R},${G},${B},.9)`;
      ctx.shadowBlur = 10 * d;
      ctx.globalAlpha = .55;
      ctx.fill();
      ctx.globalAlpha = 1;
    }
    // bright core line (only while listening)
    if (mode === 'listen') {
    ctx.shadowBlur = 6 * d; ctx.shadowColor = 'rgba(255,255,255,.8)';
    const core = ctx.createLinearGradient(left, 0, left + span, 0);
    core.addColorStop(0, 'rgba(255,255,255,0)'); core.addColorStop(.5, `rgba(255,255,255,${.35 + level * .5})`); core.addColorStop(1, 'rgba(255,255,255,0)');
    ctx.fillStyle = core; ctx.fillRect(left, H / 2 - .5 * d, span, 1 * d);
    }
    ctx.shadowBlur = 0; ctx.globalCompositeOperation = 'source-over';
  }
  // idle, faded out and the spring at rest: nothing left to draw (the canvas was just cleared)
  if (mode !== 'idle' || energy > .01 || level > .001 || Math.abs(vel) > .001) requestAnimationFrame(frame);
  else { looping = false; aura.style.setProperty('--lvl', '0'); }
}

// ── wiring ──
const T = window.__TAURI__;
const report = data => { try { T?.core.invoke('ui_report', { page: 'overlay', data }); } catch {} };
window.addEventListener('error', e => report({ error: String(e.message) }));
function inspect({ phase, text }) {
  // what the user would actually see: pill geometry + how much of the wave canvas is lit.
  // This ends up in murmur.log, so never any words from the pill or the dictation: only a count.
  const r = pill.getBoundingClientRect(), cs = getComputedStyle(pill);
  let lit = 0;
  try {
    const px = ctx.getImageData(0, 0, canvas.width, canvas.height).data;
    for (let i = 3; i < px.length; i += 4) if (px[i] > 24) lit++;
    lit = +(lit / (px.length / 4)).toFixed(3);
  } catch {}
  report({ phase, pillWidth: Math.round(r.width), pillHeight: Math.round(r.height), opacity: +cs.opacity, waveCoverage: lit,
    canvasOpacity: +getComputedStyle(canvas).opacity, chars: (text || '').length, level: +level.toFixed(2), bodyBg: getComputedStyle(document.body).backgroundColor });
}
if (T) {
  T.event.listen('phase', e => { render(e.payload); setTimeout(() => inspect(e.payload), 700); });
  T.event.listen('level', e => { target = e.payload; });
  T.event.listen('quiet', e => { if (mode === 'listen') setQuiet(e.payload); });
  // backup dismiss from Rust (JS timers can be throttled while this window is in the background)
  T.event.listen('dismiss', () => {
    if (mode === 'listen' || mode === 'think') return;
    gen++;
    pill.classList.add('hide'); pill.classList.remove('show');
    aura.className = 'aura'; mode = 'idle'; setW(56);
  });
} else {
  // browser preview: simulate a session
  const demo = [['listening', 0], ['transcribing', 3800], ['rewriting', 4600], ['done', 5800]];
  const loop = () => demo.forEach(([phase, at]) => setTimeout(() => render({ phase, detail: phase === 'rewriting' ? 'Claude' : phase === 'listening' ? 'Email · Mail' : null, text: 'Can you send me the report by Thursday? Thanks!' }), at));
  loop(); setInterval(loop, 8000);
  setInterval(() => { target = mode === 'listen' ? Math.max(0, Math.min(1, .35 + Math.sin(performance.now() / 260) * .3 + (Math.random() - .5) * .5)) : 0; }, 70);
  document.body.style.background = '#2b2f3a';
}
