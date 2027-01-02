'use strict';
// The decision desk: one ask at a time, an answer in a tap or two, then the next.
const $ = (s, root = document) => root.querySelector(s);
const $$ = (s, root = document) => [...root.querySelectorAll(s)];
const esc = v => String(v ?? '').replace(/[&<>"']/g, c => ({'&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;'})[c]);
// Which desk this is, whose answers they are, and which build of the page is open.
const {desk: DESK = '', user: USER = 'User', build: BUILD = ''} = typeof document === 'undefined' ? {} : document.body.dataset;
// Who wrote a comment; an agent's reply also names the session it came from.
const speaker = (c) => c.session && c.session !== c.author ? `${c.author} (${c.session})` : c.author;
const KIND = {decide: 'Decide', look: 'Look', do: 'Do', grill: 'Grill', hands: 'Hands', completion: 'Notice'};
// A Completion notice says how its work ended; that is its kind on the page.
const ENDING = {finished: 'Finished', failed: 'Failed', blocked: 'Blocked'};
const kindWord = a => ENDING[a.ending] || KIND[a.kind] || a.kind;
const kindTag = a => `<span class="kind k-${esc(a.kind)}${a.ending ? ' e-' + esc(a.ending) : ''}">${esc(kindWord(a))}</span>`;
const ORDER = {grill: 0, decide: 1, look: 2, do: 3, hands: 4, completion: 5};
// asks: the list, a short line each; ask: the open one, whole; files: what goes with each answer.
const state = {asks: [], change: 0, ask: null, files: new Map(), id: null, round: 1, archive: false, work: false, selected: null, marks: [], dirty: false, saving: null, pending: null, changing: false, stale: false, base: '[]',
  // stored: the answers kept on the desk and not sent, by ask; ticked: those chosen among them; clean: the open ask as nothing was written on it here.
  untold: null, stored: new Map(), storedChange: -1, ticked: new Set(), clean: '',
  // from: the stored answer the open one was begun on, by its change; closing, dropping: the notices closed and the stored answers dropped here that the desk has not heard of; posting: how many of those are on their way.
  from: 0, closing: new Set(), dropping: new Map(), posting: 0};
let noticeTimer, viewer = null;

// The line that was not told and that the notice is about now, or 'any' when it says how many are left.
let untoldSaid = null;
// What can be done about it stands below as buttons, with one to close it. Each has the notice until it says
// something else, in the same width: a second click never falls on what is behind or on another button.
function notify(message, persistent = false, offers = null) {
  const n = $('#notice');
  n.textContent = message;
  untoldSaid = null;
  n.classList.toggle('offers', !!offers);
  if (offers?.length) {
    const row = document.createElement('div');
    for (const [label, run] of [...offers, ['Not now', () => n.hidden = true]]) {
      const button = document.createElement('button');
      button.className = 'link';
      button.textContent = label;
      button.onclick = run;
      row.append(button);
    }
    n.append(row);
  }
  n.hidden = false;
  clearTimeout(noticeTimer);
  if (!persistent) noticeTimer = setTimeout(() => n.hidden = true, 3500);
}

// Runs one of the desk's commands. What it throws says why, with the code of the refusal if the desk gave one.
async function call(command, asked = {}, signal) {
  const response = await reach('/api/call/' + command, {method: 'POST', signal, headers: {'Content-Type': 'application/json'}, body: JSON.stringify({desk: DESK, ...asked})});
  if (!response.ok) throw await refusal(response);
  return response.json();
}
// A browser says only that it failed to fetch.
const reach = (url, asked) => fetch(url, asked).catch(e => { throw e.name === 'AbortError' ? e : Error('the desk cannot be reached.'); });
async function refusal(response) {
  let error;
  try { ({error} = await response.json()); } catch {}
  return Object.assign(Error(error?.message || `Request failed (${response.status})`), {code: error?.code});
}

// The page changed under this open one: load again, keeping the draft, so new kinds of asks show as they are.
// While there are files to send or a send in flight it waits.
function outdated(served) {
  if (!served || served === BUILD || isUnsafe() || state.sending || [...state.files.values()].some(files => files.some(it => it.file))) return false;
  if (state.id) saveDraft();
  location.reload();
  return true;
}

// ---- What the desk sends, as the page reads it ----
// A mark on a document counts characters; JavaScript counts an emoji as two. Both ways:
const unitsOf = (text, at) => { let units = 0; for (const c of text) { if (at-- <= 0) break; units += c.length; } return units; };
const charsOf = (text, at) => [...text.slice(0, at)].length;
const moved = (marks, text, to) => (marks || []).map(m => isTextMark(m) && text ? {...m, start: to(text, m.start), end: to(text, m.end)} : m);
function roundOf(r) {
  const round = {...r, marks: moved(r.marks, r.doc?.text, unitsOf)};
  if (!round.questions?.length) delete round.questions;
  return round;
}
const askOf = a => ({...roundOf(a), history: (a.history || []).map(roundOf)});
const sentMarks = (marks, a) => moved(marks, a?.doc?.text, charsOf);

const num = id => Number(String(id).replace(/^\D+/, ''));
const isWaiting = a => a.status === 'open' && !state.stored.has(a.id) && !state.closing.has(a.id);
const current = () => state.ask?.id === state.id ? state.ask : null;
function visible() {
  return state.asks.filter(a => state.archive ? a.status !== 'open' : isWaiting(a))
    .sort((a, b) => state.archive ? num(b.id) - num(a.id) : (ORDER[a.kind] ?? 3) - (ORDER[b.kind] ?? 3) || num(a.id) - num(b.id));
}
// Those the pane stands over: what waits, then what is stored.
const listed = () => state.archive ? visible() : [...visible(), ...storedAsks()];
const storedAsks = () => [...state.stored.keys()].map(id => state.asks.find(a => a.id === id)).filter(Boolean);
const mediaList = a => [...(a.media || []), ...(a.options || []).flatMap(o => o.media || []), ...(a.questions || []).flatMap(mediaList)];
function mediaKind(m) {
  const p = (m.path || '').toLowerCase();
  return /\.(mp4|webm|mov|m4v|ogv)$/.test(p) ? 'video' : /\.(html?)$/.test(p) ? 'html' : /\.(png|jpe?g|webp|gif|bmp|avif|svg)$/.test(p) ? 'image' : 'file';
}
const mediaURL = (m, round = state.round, id = state.id) => ['/api/desk/shown', DESK, id, round || 1, m.id].map((part, i) => i ? encodeURIComponent(part) : part).join('/');
const thumbURL = (m, a) => (a ? mediaURL(m, a.round || 1, a.id) : mediaURL(m)) + '?small=true';
// Options are lettered A, B, C. Agents often write the letter into the name ("B: a place"); that
// label is the option's letter and is not repeated in its name.
const LETTERS = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ';
function labelled(a) {
  const os = a.options || [];
  return os.length > 1 && os.every((o, i) => new RegExp('^' + LETTERS[i] + '([:.),]|\\s)').test(o.name));
}
// A name that brings its own letter or number ("B: a place", "2. Vessels") shows that one, never both.
const OWN = /^([A-Z]|\d{1,2})[:.)]\s*/;
function letter(a, o) {
  const i = (a.options || []).indexOf(o);
  const own = OWN.exec(o.name);
  return own ? own[1] : LETTERS[i] || '?';
}
function label(a, o) {
  const name = String(o.name);
  if (/^[A-Z]$/.test(name)) return '';
  const rest = OWN.test(name) ? name.replace(OWN, '') : labelled(a) ? name.replace(/^[A-Z],?\s+/, '') : name;
  return rest.charAt(0).toUpperCase() + rest.slice(1);
}
const clip = (t, n) => t.length > n ? t.slice(0, n - 1).trimEnd() + '…' : t;
function recommended(a, o) {
  const r = String(a.recommend || '').trim();
  if (!r) return false;
  if (r === o.name || r.startsWith(o.name) || label(a, o) && r.startsWith(label(a, o))) return true;
  const n = /^(\d+)[.):\s]/.exec(r);
  if (n) return n[1] === letter(a, o) || new RegExp('^' + n[1] + '\\D').test(label(a, o));
  const named = /^([A-Z])([:.),]|\s)/.exec(r);
  if (named && named[1] === letter(a, o) && (/[:.),]/.test(named[2]) || labelled(a))) return true;
  // "Both: it costs a day" names the option "Both, switchable"; only when exactly one option fits.
  const head = r.split(/[:—–]/)[0].replace(/[.,;]+$/, '').trim();
  const fits = x => { const l = label(a, x); return head.length && l.startsWith(head) && !/[\p{L}\d]/u.test(l[head.length] || ''); };
  return head.length < 40 && fits(o) && (a.options || []).filter(fits).length === 1;
}
const optionOfName = (a, name) => (a.options || []).find(o => o.name === name);
const shortName = (a, name) => { const o = optionOfName(a, name); return o ? letter(a, o) : clip(String(name), 18); };
function formatDate(at) {
  const d = new Date(at);
  return !at ? '' : isNaN(d) ? at : d.toLocaleString(undefined, {month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit'});
}
const time = t => Math.floor(t / 60) + ':' + (t % 60).toFixed(1).padStart(4, '0');

// ---- The list ----
const thumbOf = a => a.picture ? `<img src="${esc(thumbURL({id: a.picture}, a))}" alt="" loading="lazy">` : '';
const row = (a, says) => `<button class="row ${a.id === state.id ? 'on' : ''}" data-ask="${esc(a.id)}"><span class="row-text">${kindTag(a)}<strong>${esc(a.title)}</strong><small>${esc(says)}</small></span>${thumbOf(a)}</button>`;
const openRows = root => $$('[data-ask]', root).forEach(b => b.onclick = () => openAsk(b.dataset.ask));
function renderInbox() {
  renderStored();
  if (state.work) return renderWork();
  const open = state.asks.filter(isWaiting).length;
  $('#count').textContent = open || '';
  $('#inbox').innerHTML = visible().map(a => {
    const meta = [a.id, a.doc, a.questions ? a.questions + ' questions' : '', a.options ? a.options + ' options' : '', a.status !== 'open' ? a.says : ''].filter(Boolean).join(' · ');
    return row(a, meta);
  }).join('') || `<div class="clear"><p>${state.archive ? 'Nothing answered yet.' : 'All clear.'}</p><small>${state.archive ? '' : 'New asks appear here as agents post them.'}</small></div>`;
  openRows($('#inbox'));
}

// ---- Stored answers: kept on the desk, and nobody told until they are sent or discussed ----
async function readUntold() {
  const {asks} = await call('untold_list'), before = state.untold;
  state.untold = new Map(asks.map(it => [it.id, it]));
  // The last is said, with how many more there are: one notice takes the place of another.
  const it = asks.findLast(it => before?.get(it.id)?.round !== it.round);
  if (it) sayUntold(it);
  else if (untoldSaid && !asks.some(it => untoldSaid === 'any' || it.line === untoldSaid)) $('#notice').hidden = true;
  renderUntold();
}
function sayUntold(it) {
  const more = state.untold.size - 1;
  notify(`Your answer to ${it.id} is saved, but ${it.session} was not told: ${it.why}${more > 0 ? `. ${more} more under Answered` : ''}`, true, [
    ['Send to a session…', () => { $('#notice').hidden = true; tab('archive'); openAsk(it.id); }],
    ['No need to send', () => dropUntold(it)],
  ]);
  untoldSaid = it.line;
}
// What became of one that was dealt with. The next shows only when asked for: a second click would deal with it
// unread.
function sayDealtWith(done) {
  const left = state.untold.size;
  if (!left) return notify(done, false, []);
  notify(`${done} ${left === 1 ? '1 more was' : `${left} more were`} not told.`, true, [
    ['Show next', () => { const next = [...state.untold.values()].at(-1); if (next) sayUntold(next); }],
  ]);
  untoldSaid = 'any';
}
async function dropUntold(it) {
  // What is said of it stays until this is answered.
  untoldSaid = null;
  try { await call('untold_drop', {id: it.id, line: it.line}); } catch (e) { return notify(`It still waits: ${e.message}`, true); }
  await readUntold();
  sayDealtWith(`Your answer to ${it.id} stays saved and is not sent.`);
}
// An answer whose session was not told says so, and offers the sessions that asked here: the page cannot see
// what runs.
let untoldShown = '', isTelling = false;
async function renderUntold(drawn = false) {
  const a = current(), box = $('#untold'), it = a && a.status !== 'open' && state.untold?.get(a.id);
  if (!a || !box) return;
  const is = it && it.round === (a.round || 1) ? it : null, shown = JSON.stringify([a.id, is]);
  if (!drawn && (isTelling || shown === untoldShown)) return;
  untoldShown = shown;
  box.innerHTML = is ? `<div class="stored-on"><b>${esc(is.session)} was not told of your answer</b><p>${esc(is.why)}</p><button class="link">No need to send</button></div>` : '';
  if (!is) return;
  const nobody = () => { $('.link', box).onclick = () => dropUntold(is); };
  nobody();
  let askers;
  try { ({askers} = await call('stored_list', {askers: true})); } catch { return; }
  if (untoldShown !== shown || $('#untold') !== box || !askers?.length) return;
  box.innerHTML = box.innerHTML.replace('<button class="link">', `<form><select aria-label="Session">${askers.map(name => `<option${name === is.session ? ' selected' : ''}>${esc(name)}</option>`).join('')}</select><button class="primary">Send to it</button></form><button class="link">`);
  nobody();
  $('form', box).onsubmit = e => { e.preventDefault(); tellSession(a.id, $('select', box).value, $('button', box)); };
}
async function tellSession(id, session, button) {
  isTelling = true;
  let told = '';
  if (button) { button.disabled = true; button.textContent = 'Sending…'; }
  try {
    await call('untold_tell', {id, session});
    told = `${session} was told.`;
  } catch (e) { notify(`${session} was not told: ${e.message}`, true); }
  if (button) { button.disabled = false; button.textContent = 'Send to it'; }
  isTelling = false;
  await readUntold();
  if (told) sayDealtWith(told);
}
async function readStored() {
  const {stored, change} = await call('stored_list');
  if (change < state.storedChange) return;
  state.storedChange = change;
  state.stored = new Map(stored.filter(it => state.dropping.get(it.id) !== it.change).map(it => [it.id, it]));
  storedChanged();
}
// The open ask shows what is stored for it now, beside what was written on it here.
function storedChanged() {
  for (const id of state.ticked) if (!state.stored.has(id)) state.ticked.delete(id);
  const a = current();
  if (a && !state.sending && !viewer && (state.stored.get(a.id)?.change || 0) !== state.from && content() === state.clean) showAsk(a, false);
  else if (a) renderStoredOn(a);
  renderInbox();
}
// What a stored answer says, in a line.
function storedLine(a, it) {
  const n = Object.keys(it.answer.answers || {}).length;
  return [a.id, ...(it.answer.options || []), n ? n + ' answered' : '', it.answer.comment, it.marks?.length ? it.marks.length + (it.marks.length > 1 ? ' marks' : ' mark') : ''].filter(Boolean).join(' · ');
}
function renderStored() {
  const pane = $('#stored-pane'), all = storedAsks();
  pane.hidden = state.archive || state.work || !all.length;
  if (pane.hidden) { closeDiscuss(); return; }
  $('#stored').innerHTML = `<label class="stored-head"><input type="checkbox" id="tick-all" aria-label="All of them" ${all.every(a => state.ticked.has(a.id)) ? 'checked' : ''}><b>Stored</b> ${all.length}</label>
    <div class="stored-rows">${all.map(a => {
      const it = state.stored.get(a.id);
      return `<div class="stored-row"><input type="checkbox" data-tick="${esc(a.id)}" aria-label="Choose ${esc(a.id)}" ${state.ticked.has(a.id) ? 'checked' : ''}><div>${row(a, storedLine(a, it))}${it.refused ? `<p class="why-not">${esc(it.refused)}</p>` : ''}</div></div>`;
    }).join('')}</div>
    <div class="stored-acts"><button id="send-ticked" class="primary" ${state.ticked.size ? '' : 'disabled'}>Send answers</button><button id="discuss-with" class="ghost" ${state.ticked.size ? '' : 'disabled'}>Discuss with…</button></div>`;
  openRows($('#stored'));
  $('#tick-all').onchange = e => { state.ticked = new Set(e.target.checked ? all.map(a => a.id) : []); renderStored(); };
  $$('[data-tick]').forEach(box => box.onchange = () => { state.ticked[box.checked ? 'add' : 'delete'](box.dataset.tick); renderStored(); });
  $('#send-ticked').onclick = sendTicked;
  $('#discuss-with').onclick = openDiscuss;
}
const refTo = id => ({desk: DESK, id, change: state.stored.get(id).change});
// The ones chosen, as they are shown. One written on since it was stored is not what would go.
function chosen() {
  if (state.sharing) return [];
  if (state.id) saveDraft();
  const asks = storedAsks().filter(a => state.ticked.has(a.id));
  const written = asks.filter(a => readDraft(draftKey(a.id, a.round))).map(a => a.id);
  if (!written.length) return asks.map(a => refTo(a.id));
  notify(`You changed your answer to ${written.join(', ')} since you stored it. Store it again first.`, true);
  return [];
}
// These name the desk of each ask themselves, so the command names none.
const onStored = (command, asked) => call(command, {...asked, desk: undefined});
async function sendTicked() {
  const asks = chosen();
  if (!asks.length) return;
  state.sharing = true;
  try {
    const {sent, refused} = await onStored('stored_send', {asks, via: HERE});
    for (const {ask} of sent) forgetStored(ask.id);
    for (const it of refused) if (state.stored.has(it.id)) state.stored.get(it.id).refused = it.why;
    state.ticked.clear();
    closeDiscuss();
    const went = sent.length === 1 ? '1 answer sent. ' : sent.length ? sent.length + ' answers sent. ' : '';
    notify(went + refused.map(it => `Not sent: ${it.why.includes(it.id) ? '' : it.id + ': '}${it.why}.`).join(' '), refused.length > 0);
    const isGone = sent.some(it => it.ask.id === state.id);
    if (isGone) state.id = null;
    await refresh();
    if (isGone && !state.id) await openNext(visible()[0]);
  } catch (e) {
    notify('Not sent: ' + e.message, true);
  } finally {
    state.sharing = false;
    renderInbox();
  }
}
function forgetStored(id) {
  state.stored.delete(id);
  state.ticked.delete(id);
}
function dropStored(id) {
  const it = state.stored.get(id), asks = [refTo(id)];
  const back = () => {
    state.dropping.delete(id);
    if (!state.stored.has(id)) state.stored.set(id, it);
    storedChanged();
    readStored().catch(() => {});
  };
  offerUndo('Stored answer dropped.', async () => {
    try {
      await onStored('stored_drop', {asks});
      await readStored().catch(() => {});
      state.dropping.delete(id);
    } catch (e) { back(); notify('Not dropped: ' + e.message, true); }
  }, back);
  state.dropping.set(id, it.change);
  forgetStored(id);
  storedChanged();
}
// The stored answer takes the place of what was being written.
function useStored(a) {
  saveDraft();
  const key = draftKey(), draft = readDraft(key), had = state.files.get(key);
  offerUndo('What you were writing is put aside.', () => {}, () => {
    if (draft) keepDraft(key, draft);
    if (had) state.files.set(key, had);
    if (isShown(key)) showAsk(current(), false);
  });
  dropDraft(key);
  state.files.delete(key);
  showAsk(a, false);
}
// What is being written is to take the place of the stored answer that is shown.
function keepMine(a) {
  state.from = state.stored.get(a.id)?.change || 0;
  // It is no longer what the ask opened with, so it is a draft whatever it says.
  state.clean = null;
  saveDraft();
  renderStoredOn(a);
}
function closeDiscuss() { $('#discuss').hidden = true; }
// The page cannot see what runs, so it offers the sessions that asked here; the desk tells the one chosen.
async function openDiscuss() {
  const form = $('#discuss');
  if (!form.hidden) return closeDiscuss();
  let askers;
  try { ({askers} = await call('stored_list', {askers: true})); } catch (e) { notify(e.message, true); return; }
  if (!askers?.length) { notify('No session has asked on this desk.'); return; }
  form.innerHTML = `<select aria-label="Session">${askers.map(name => `<option>${esc(name)}</option>`).join('')}</select><input type="text" placeholder="A note, if you like" aria-label="Note"><button class="primary">Discuss</button>`;
  form.hidden = false;
  form.onsubmit = async e => {
    e.preventDefault();
    const session = $('select', form).value, note = $('input', form).value.trim(), asks = chosen();
    if (!asks.length) return;
    state.sharing = true;
    const button = $('button', form);
    button.disabled = true;
    button.textContent = 'Telling…';
    try {
      await onStored('stored_discuss', {asks, session, note});
      closeDiscuss();
      state.ticked.clear();
      renderStored();
      notify(`${session} told. Your answers stay stored.`);
    } catch (e) { notify(`${session} was not told: ${e.message}`, true); } finally {
      state.sharing = false;
      button.disabled = false;
      button.textContent = 'Discuss';
    }
  };
  $('select', form).focus();
}

// ---- Undo: what says nothing of its own waits a moment before the desk hears of it, as in the app ----
const UNDO_MS = 6000;
let undoable = null;
function offerUndo(says, go, back) {
  letGo();
  undoable = {go, back, timer: setTimeout(letGo, UNDO_MS)};
  $('#undo-says').textContent = says;
  $('#undo').hidden = false;
}
function takeUndo() {
  const it = undoable;
  undoable = null;
  clearTimeout(it?.timer);
  $('#undo').hidden = true;
  return it;
}
async function letGo() {
  const it = takeUndo();
  if (!it) return;
  state.posting++;
  try { await it.go(); } finally { state.posting--; }
}
function undo() { takeUndo()?.back(); }
// Leaving the page now would lose something.
const isUnsafe = () => !!(state.saving || state.posting || undoable || unkept.size);

// ---- Work: what the agents are doing, from the project's Beads ----
const ago = at => { const h = (Date.now() - new Date(at)) / 36e5; return !at ? '' : h < 1 ? 'just now' : h < 24 ? Math.round(h) + ' h ago' : Math.round(h / 24) + ' d ago'; };
async function renderWork(fresh) {
  $('#count').textContent = state.asks.filter(isWaiting).length || '';
  const box = $('#inbox');
  if (!box.querySelector('.work')) box.innerHTML = '<div class="work"><p class="quiet">Reading the Beads…</p></div>';
  let p;
  try { p = await call('work_show', {fresh: !!fresh}); } catch (e) { box.innerHTML = `<div class="work"><p class="quiet">${esc(e.message)}</p></div>`; return; }
  if (!state.work) return;
  const s = p.slice, total = s && s.done + s.working + s.waiting || 1;
  const job = b => `<div class="job"><b>${esc(b.title)}</b><small>${esc(b.id)}${b.assignee ? ' · ' + esc(b.assignee) : ''} · ${ago(b.at)}</small></div>`;
  box.innerHTML = `<div class="work"><button class="refresh" type="button">Refresh</button>${s ? `<h3>${esc(s.title || s.id)}</h3>
    <div class="meter"><i class="done" style="flex:${s.done}"></i><i class="working" style="flex:${s.working}"></i><i style="flex:${s.waiting}"></i></div>
    <div class="legend"><span>${s.done} done</span><span>${s.working} under way</span><span>${s.waiting} to do</span><span>${Math.round(100 * s.done / total)}%</span></div>` : ''}
    <h3>Agents at work · ${p.working.length}</h3>${p.working.map(job).join('') || '<p class="quiet">Nothing in progress.</p>'}
    <h3>Done this week · ${p.done.length}</h3>${p.done.slice(0, 40).map(job).join('') || '<p class="quiet">Nothing closed this week.</p>'}</div>`;
  box.querySelector('.refresh').onclick = e => { e.target.disabled = true; e.target.textContent = 'Reading…'; renderWork(true); };
}

// A text ask is a page to move on from or to send round again, and its verdict reads that way.
const PAGE_VERDICT = {accept: 'Move on', 'send back': 'Another round'};
const verdictWord = (a, v) => a.kind === 'hands' && v === 'send back' ? "Can't do this" : v === 'marks' ? (a.marks?.length ? 'Marks only' : a.answer?.comment || !a.answer?.attachments?.length ? 'Words only' : 'Files only') : (a.doc && PAGE_VERDICT[v]) || {accept: 'Accepted', 'send back': 'Sent back', acknowledge: 'Done', reject: 'Rejected', elsewhere: 'Answered elsewhere', 'close work': 'Work closed'}[v] || v;
// Marks, words or files alone can be the answer: no verdict needed.
const written = () => state.marks.length ? 'marks' : $('#reply')?.value.trim() ? 'words' : files().length ? 'files' : '';
function answerLine(a) {
  if (!a.answer) return a.status;
  if (a.answer.verdict === 'grill') return `Answered ${Object.keys(a.answer.answers || {}).length} of ${a.questions.length}`;
  const v = a.answer.verdict === 'pick' ? 'Chose ' + (a.answer.options || []).map(n => { const o = optionOfName(a, n); return o ? letter(a, o) + ': ' + clip(label(a, o), 40) : n; }).join(', ') : verdictWord(a, a.answer.verdict);
  return v;
}

// What an answer sent from here says it was given in.
const HERE = 'the browser page';
// Where an answer was given when it was not in the app, such as on ChatGPT.
const givenOn = answer => answer?.via ? ` (on ${answer.via})` : '';

// ---- Drafts ----
const draftKey = (id = state.id, round = state.round) => 'ahjo-desk-draft-' + DESK + '-' + id + '-r' + (round || 1);
// What is written on the open ask, to know whether it is more than what the desk has.
const content = (text = $('#reply')?.value || '') => JSON.stringify([text, state.selected, state.marks, state.grill, files().map(f => f.name)]);
// Drafts the browser would not keep: only this open page has them.
const unkept = new Map();
function readDraft(key) {
  try { return JSON.parse(unkept.get(key) ?? localStorage.getItem(key) ?? 'null'); } catch { return null; }
}
function keepDraft(key, draft) {
  const text = JSON.stringify(draft);
  try {
    localStorage.setItem(key, text);
    unkept.delete(key);
  } catch {
    if (!unkept.size) notify('This browser cannot keep your draft. Send or store it before you leave the page.', true);
    unkept.set(key, text);
  }
}
function dropDraft(key) {
  unkept.delete(key);
  try { localStorage.removeItem(key); } catch {}
}
function saveDraft() {
  if (content() === state.clean && !isSaving()) return dropDraft(draftKey());
  keepDraft(draftKey(), {text: $('#reply')?.value || '', selected: state.selected, marks: state.marks, base: state.base, dirty: state.dirty || isSaving(), grill: state.grill, from: state.from});
}
// The draft of a round that is no longer the one shown.
function editDraft(key, edit) {
  const draft = readDraft(key);
  if (draft) { edit(draft); keepDraft(key, draft); }
}
// The marks of a draft that the desk does not have.
function unsentMarks(draft) {
  if (!draft?.dirty) return [];
  const had = new Set(JSON.parse(draft.base || '[]').map(m => JSON.stringify(m)));
  return (draft.marks || []).filter(m => !had.has(JSON.stringify(m)));
}
// What was written on earlier rounds of `a` and never sent, as words of the answer to this one: what was picked and marked was on what those rounds showed. The drafts stay until that answer has gone, so that their marks are still drawn there.
function carryDrafts(a, stored) {
  const words = [];
  let isOnStored = false;
  for (const r of a.status === 'open' ? a.history || [] : []) {
    const key = draftKey(a.id, r.round), draft = readDraft(key), had = state.files.get(key) || [];
    const isNew = f => f.file && !files().includes(f);
    if (had.some(isNew)) { files().push(...had.filter(isNew)); words.push(''); }
    state.files.delete(key);
    if (!draft || draft.carried) continue;
    const marks = unsentMarks(draft).map(m => `Round ${r.round || 1}, ${markSays(m, r, true)}`);
    words.push(...[draft.text, ...Object.values(draft.grill || {}).map(g => g.comment), marks.join('\n')].filter(it => it?.trim()));
    if (stored && draft.from === stored.change) isOnStored = true;
    keepDraft(key, {...draft, carried: true});
  }
  return {words: words.filter(Boolean), isAny: words.length > 0, isOnStored};
}
// The answer to `a` has gone, and what was written on its earlier rounds with it.
function dropDrafts(id, round) {
  for (let r = round; r > 0; r--) if (r === round || readDraft(draftKey(id, r))?.carried) dropDraft(draftKey(id, r));
}
const isShown = key => !!state.id && draftKey() === key;
const isSaving = () => !!state.saving && isShown(state.saving);

// ---- Live refresh ----
// Reads what is on the desk. An answer that comes late never puts back what was before.
async function refresh(initial = false) {
  const result = await call('ask_list');
  if (result.change >= state.change) {
    state.change = result.change;
    state.asks = result.asks;
    renderInbox();
  }
  if (initial) {
    const hash = location.hash.slice(1);
    if (state.asks.some(a => a.id === hash)) {
      if (state.asks.find(a => a.id === hash).status !== 'open') tab('archive');
      await openAsk(hash);
    } else if (visible().length && matchMedia('(min-width: 900px)').matches) await openAsk(visible()[0].id, false);
    else renderEmpty();
    return;
  }
  const line = state.asks.find(a => a.id === state.id);
  if (line && current() && line.revision > current().revision) take(await read(state.id));
  settle();
}
const read = async id => askOf(await call('ask_show', {id}));
// What the page shows of an ask apart from its marks: a change of it draws the ask again.
const shownOf = a => JSON.stringify([a.status, a.answer, a.comments, a.dropped, a.kind === 'hands' ? 0 : a.check]);
// Takes a newer state of the open ask, keeping what is being written.
function take(a) {
  const before = current();
  if (!before || a.id !== before.id || a.revision < before.revision) return;
  const isNew = (a.round || 1) !== state.round;
  if (isNew) {
    // What is being written at a mark is part of it.
    if (state.pending) saveNote();
    const pen = ($('#pen')?.value || '').trim();
    if (paper.writing && pen && pen !== paper.writing.text) savePen();
    saveDraft();
    state.dirty = false;
    state.pending = null;
    if (viewer) closeViewer();
    if (!showAsk(a, false)) notify('A new round arrived for this ask.');
    return;
  }
  state.ask = a;
  if (!state.dirty && !isSaving() && !state.pending) {
    state.marks = structuredClone(a.marks);
    state.base = JSON.stringify(a.marks);
    renderMarks();
  }
  if (a.kind === 'hands') renderHands();
  if (shownOf(a) !== shownOf(before)) state.stale = true;
}
// Draws the open ask again once nothing is being marked, with the words and the caret where they were.
function settle() {
  const a = current();
  if (!state.stale || !a || viewer || paper.passage || paper.writing || state.sending) return;
  state.stale = false;
  const at = document.activeElement, words = at?.dataset?.gwords;
  const caret = at?.id === 'reply' || words ? [at.selectionStart, at.selectionEnd] : null;
  const isOpen = $('.more')?.open, scroll = [window.scrollY, $('#detail').scrollTop];
  renderDetail(a, $('#reply')?.value || '');
  if (isOpen) $('.more').open = true;
  window.scrollTo(0, scroll[0]);
  $('#detail').scrollTop = scroll[1];
  const box = words ? $$('[data-gwords]').find(t => t.dataset.gwords === words) : $('#reply');
  if (caret && box) { box.focus({preventScroll: true}); box.setSelectionRange(...caret); }
}

// ---- One ask ----
let opening = 0;
const newest = id => state.asks.find(a => a.id === id)?.revision || 0;
async function openAsk(id, focus = true) {
  const turn = ++opening;
  let a;
  try {
    // It may have changed while it was read, with the change already in the list.
    for (let tries = 0; !a || a.revision < newest(id) && tries < 3; tries++) a = await read(id);
  } catch (e) { notify(e.message, true); return; }
  // Another was opened since.
  if (turn !== opening) return;
  if (state.id) saveDraft();
  if (current()?.id === id && current().revision > a.revision) a = current();
  showAsk(a, focus);
}
// Whether it took in what was written on an earlier round.
function showAsk(a, focus) {
  state.id = a.id;
  state.ask = a;
  state.round = a.round || 1;
  state.marks = structuredClone(a.marks);
  state.base = JSON.stringify(a.marks);
  state.selected = a.answer?.options?.[0] || null;
  state.grill = structuredClone(a.answer?.answers || {});
  state.dirty = false;
  state.pending = null;
  state.changing = false;
  state.stale = false;
  Object.assign(paper, {passage: null, writing: null, changes: true, sig: ''});
  document.body.classList.remove('writing');
  let text = fromStored(a);
  state.clean = content(text);
  const draft = readDraft(draftKey());
  if (draft) {
    text = draft.text || '';
    state.from = draft.from || 0;
    if (draft.selected !== undefined && a.status === 'open') state.selected = draft.selected;
    if (draft.grill && a.status === 'open') state.grill = draft.grill;
    if (draft.dirty) { state.marks = draft.marks || []; state.base = draft.base || state.base; state.dirty = true; }
  }
  const late = carryDrafts(a, state.stored.get(a.id));
  if (late.isAny) text = [late.isOnStored && !draft ? '' : text, ...late.words].filter(words => words.trim()).join('\n\n');
  renderDetail(a, text);
  if (late.isAny) {
    saveDraft();
    notify('What you had written on the round before is now in your answer to this one, not sent.');
  }
  // Nothing of its own was written: it follows what is stored.
  if (content() === state.clean) state.from = state.stored.get(a.id)?.change || 0;
  renderInbox();
  history.replaceState(null, '', '#' + a.id);
  if (focus) {
    document.body.classList.add('viewing');
    window.scrollTo(0, 0);
    $('#detail').scrollTop = 0;
  }
  return late.isAny;
}
// Puts what is stored for `a` in the answer, and returns its words. A later round takes only its words and files: what was picked and marked was on the round before.
function fromStored(a) {
  const it = a.status === 'open' ? state.stored.get(a.id) : null, isOther = it && it.round !== state.round;
  state.from = it?.change || 0;
  // A changed answer keeps the files that came with the one before. Those not yet on the desk stay beside what is stored.
  const came = ((it || a).answer?.attachments || []).map(sent => ({name: sent.name, sent})), had = files();
  if (it && had.from !== it.change) state.files.set(draftKey(), Object.assign([...came, ...had.filter(f => f.file && !f.sent)], {from: it.change}));
  else if (!state.files.has(draftKey())) state.files.set(draftKey(), came);
  if (!it) return '';
  if (isOther) return storedWords(it);
  state.selected = it.answer.options?.[0] || null;
  state.grill = structuredClone(it.answer.answers || {});
  state.marks = moved(it.marks, a.doc?.text, unitsOf);
  state.dirty = JSON.stringify(state.marks) !== state.base;
  return it.answer.comment || '';
}
const storedWords = it => [it.answer.comment, ...Object.values(it.answer.answers || {}).map(g => g.comment), ...(it.marks || []).map(m => m.text)].filter(words => words?.trim()).join('\n\n');
function storedHTML(a) {
  const it = state.stored.get(a.id);
  if (!it) return '';
  const isElsewhere = a.status === 'open' && a.id === state.id && it.change !== state.from;
  const picks = [...(it.answer.options || []), ...Object.values(it.answer.answers || {}).map(g => g.pick)].filter(Boolean).join(', ');
  const says = a.status === 'open' && !isElsewhere ? '' : [picks, storedWords(it)].filter(Boolean).map(words => `<p>${esc(words)}</p>`).join('');
  return `<div class="stored-on"><b>${isElsewhere ? 'Stored elsewhere since you began yours' : 'Stored, not sent'}</b>${isElsewhere ? '<button id="use-stored" class="link">Use this one</button><button id="keep-mine" class="link">Keep mine</button>' : '<button id="drop-stored" class="link">Drop</button>'}${it.refused ? `<p class="why-not">${esc(it.refused)}</p>` : ''}${says}</div>`;
}

// Without drawing what is being written again.
function renderStoredOn(a) {
  $('#stored-on').innerHTML = storedHTML(a);
  $('#drop-stored')?.addEventListener('click', () => dropStored(a.id));
  $('#use-stored')?.addEventListener('click', () => useStored(a));
  $('#keep-mine')?.addEventListener('click', () => keepMine(a));
}

function renderEmpty() {
  const open = state.asks.filter(isWaiting).length;
  $('#detail').innerHTML = `<div class="empty"><h2>${open ? open + ' waiting' : 'All clear'}</h2><p>${open ? 'Pick an ask on the left.' : 'New asks appear as agents post them.'}</p></div>`;
}

// What the picture shows, in the asker's words, under it.
const captioned = (m, label = '') => mediaBlock(m, label) + (m.caption ? `<p class="caption">${esc(m.caption)}</p>` : '');
function mediaBlock(m, label = '') {
  const kind = mediaKind(m), u = mediaURL(m);
  if (kind === 'html') return `<div class="frame"><iframe src="${esc(u)}" sandbox="allow-scripts" loading="lazy" title="${esc(label || m.path)}"></iframe><a class="open" href="${esc(u)}" target="_blank" rel="noopener">Open full page ↗</a></div>`;
  if (kind === 'file') return `<a class="file" href="${esc(u)}" target="_blank" rel="noopener">${esc(m.path.split('/').pop())} ↗</a>`;
  // A clip plays where it is; the corner button opens it full screen to mark it.
  if (kind === 'video') return `<div class="shot clip"><video src="${esc(u)}" controls playsinline preload="metadata"></video><svg class="marks" data-marks="${esc(m.id)}" viewBox="0 0 1000 1000" preserveAspectRatio="none"></svg><button class="expand" data-view="${esc(m.id)}" aria-label="Full screen, to mark">⤢</button></div>`;
  return `<button class="shot" data-view="${esc(m.id)}"><img src="${esc(thumbURL(m))}" alt="${esc(label)}" loading="lazy" decoding="async"><svg class="marks" data-marks="${esc(m.id)}" viewBox="0 0 1000 1000" preserveAspectRatio="none"></svg></button>`;
}
function slides(items) {
  if (items.length < 2) return items.map(m => captioned(m)).join('');
  return `<div class="slider"><div class="slides">${items.map(m => `<div class="slide">${captioned(m)}</div>`).join('')}</div><button type="button" class="nav prev" data-step="-1" aria-label="Previous">‹</button><button type="button" class="nav next" data-step="1" aria-label="Next">›</button></div><div class="pager">${items.map((_, i) => `<button type="button" class="${i ? '' : 'on'}" data-slide="${i}" aria-label="Picture ${i + 1} of ${items.length}"><i></i></button>`).join('')}</div>`;
}

function renderDetail(a, text = '') {
  const list = listed(), i = list.findIndex(x => x.id === a.id);
  const answered = a.status !== 'open';
  const options = a.options || [];
  const doc = !!a.doc;
  $('#detail').innerHTML = `
<nav class="bar"><button id="back" aria-label="All asks">‹ All</button><span class="pos">${i >= 0 ? `${i + 1} of ${list.length}` : esc(a.id)}</span><button id="prev" aria-label="Previous" ${i > 0 ? '' : 'disabled'}>↑</button><button id="next" aria-label="Next" ${i >= 0 && i < list.length - 1 ? '' : 'disabled'}>↓</button></nav>
<article class="ask${doc ? ' has-paper' : ''}">
  <div class="eyebrow">${kindTag(a)}${esc(a.id)}${(a.round || 1) > 1 ? ' · round ' + a.round : ''} · ${esc(a.bead)}</div>
  <h1>${esc(a.title)}</h1>
  ${a.question && a.question !== a.title ? `<p class="question">${esc(a.question)}</p>` : ''}
  ${a.recommend ? `<p class="rec"><b>The agent recommends</b>${esc(a.recommend)}</p>` : ''}
  ${answered && !doc ? `<div class="answered"><b>${esc(answerLine(a) + givenOn(a.answer))}</b>${a.answer?.comment ? `<p>${esc(a.answer.comment)}</p>` : ''}${cameHTML(a)}</div>` : ''}
  <div id="stored-on"></div>
  <div id="untold"></div>
  ${doc ? paperShell(a, text) : ''}
  ${a.kind === 'hands' ? `<div id="hands">${handsHTML(a)}</div>` : ''}
  ${a.kind === 'completion' ? `<p class="question outcome">${esc(a.outcome)}</p>` : ''}
  ${(a.media || []).length ? `<div class="shared">${slides(a.media)}</div>` : ''}
  ${a.kind === 'completion' ? noticeHTML(a) : ''}
  ${a.questions ? grillHTML(a) : ''}
  ${options.map((o, n) => `<section class="option ${state.selected === o.name ? 'picked' : ''} ${recommended(a, o) ? 'is-rec' : ''}" data-option="${esc(o.name)}">
    <button class="pick" data-pick="${esc(o.name)}" aria-pressed="${state.selected === o.name}"><span class="radio"><span>${esc(letter(a, o))}</span></span><span class="oname ${label(a, o).length > 70 ? 'long' : ''}">${recommended(a, o) ? '<span class="tag">Recommended</span>' : ''}${esc(label(a, o))}</span><kbd>${n + 1}</kbd></button>
    ${o.why ? `<p class="why">${esc(o.why)}</p>` : ''}
    ${slides(o.media || [])}
  </section>`).join('')}
  <div id="marks-list" class="marks-list"></div>
  ${doc ? '' : `<label class="note"><textarea id="reply" rows="2" placeholder="${a.kind === 'completion' && !answered ? 'A word to keep with the work (optional)' : a.questions ? 'A word on the whole round (optional)' : options.length ? 'Direction for the agent (optional)' : 'A word for the agent (optional)'}">${esc(text)}</textarea></label>`}
  <div id="files" class="files"></div>
  <details class="more"><summary>Conversation${a.comments?.length ? ' · ' + a.comments.length : ''}${(a.history || []).length ? ' · earlier rounds' : ''}</summary>
    ${(a.comments || []).map(c => `<div class="comment"><b>${esc(speaker(c))}</b> <time>${esc(formatDate(c.at))}</time><p>${esc(c.text)}</p></div>`).join('') || '<p class="quiet">No conversation yet.</p>'}
    <button id="comment" class="link">Send it as a comment only</button>
    ${roundHistory(a)}
    <button id="copy-export" class="link">Copy for an agent</button>
  </details>
</article>
<div class="dock" id="dock"></div>`;
  renderFiles();
  renderDock();
  bindDetail();
  if (doc) mountPaper();
  renderMarks();
  renderUntold(true);
}

// ---- Files that go with the answer ----
const files = () => state.files.get(draftKey()) || [];
const attachedURL = (a, f) => ['/api/desk/attached', DESK, a.id, a.round || 1, f.hash].map((part, i) => i ? encodeURIComponent(part) : part).join('/');
const cameHTML = a => (a.answer?.attachments || []).length ? `<div class="came">${a.answer.attachments.map(f => {
  const u = esc(attachedURL(a, f));
  return mediaKind({path: f.name}) === 'image' ? `<a href="${u}" target="_blank" rel="noopener"><img src="${u}" alt="${esc(f.name)}"></a>` : `<a download="${esc(f.name)}" href="${u}">${esc(f.name)}</a>`;
}).join('')}</div>` : '';
const LARGEST = 25e6, MOST_FILES = 20;
function renderFiles() {
  const box = $('#files'), a = current();
  if (!box || !a) return;
  const open = a.kind !== 'hands' && (a.status === 'open' || state.changing);
  box.hidden = !open;
  box.innerHTML = files().map((f, i) => `<div><span>${esc(f.name)}</span><button class="x" data-drop-file="${i}" aria-label="Leave out ${esc(f.name)}">×</button></div>`).join('')
    + (files().some(f => f.file) ? '<small>Sent with your answer.</small><br>' : '') + '<label>Attach a file<input type="file" multiple></label>';
  $$('[data-drop-file]', box).forEach(b => b.onclick = () => { files().splice(+b.dataset.dropFile, 1); filesChanged(); });
  $('input', box).onchange = e => addFiles([...e.target.files]);
}
function filesChanged() { renderFiles(); renderDock(); }
function addFiles(chosen) {
  const big = chosen.filter(f => f.size > LARGEST), fits = chosen.filter(f => f.size <= LARGEST);
  const room = MOST_FILES - files().length;
  files().push(...fits.slice(0, room).map(file => ({name: file.name, file})));
  if (big.length) notify(`${big[0].name} is larger than 25 MB and was not attached.`, true);
  else if (fits.length > room) notify(`An answer takes ${MOST_FILES} files at most.`, true);
  filesChanged();
}
// Puts those not yet on the desk there. One that got there is not sent again when the answer is tried again.
async function sendFiles(list) {
  for (const f of list) {
    if (f.sent) continue;
    const response = await reach('/api/desk/attached?name=' + encodeURIComponent(f.name), {method: 'POST', body: f.file});
    if (!response.ok) throw await refusal(response);
    f.sent = await response.json();
  }
  return list.map(f => f.sent);
}

function renderDock() {
  const a = current();
  if (!a) return;
  const dock = $('#dock');
  if (a.kind === 'completion') return noticeDock(a, dock);
  if (a.questions) return grillDock(a, dock);
  if (a.status !== 'open' && !state.changing) {
    dock.innerHTML = `<button id="change" class="ghost wide">Change answer</button>`;
    $('#change').onclick = () => { state.changing = true; $('#paper')?.classList.remove('graded'); renderFiles(); renderDock(); };
    return;
  }
  const options = a.options || [];
  // With nothing picked, the main button takes the agent's recommendation.
  const rec = options.find(o => recommended(a, o));
  let primary, secondary;
  if (options.length) {
    primary = state.selected ? `<button id="go" class="primary">Send answer · ${esc(shortName(a, state.selected))}</button>`
      : rec ? `<button id="go" class="primary">✓ LGTM · ${esc(letter(a, rec))}</button>` : `<button class="primary" disabled>Pick an option</button>`;
    secondary = `<button id="back-out" class="ghost">None of these</button>`;
  } else if (a.doc && a.kind !== 'do') {
    primary = `<button id="go" class="primary">${PAGE_VERDICT.accept}</button>`;
    secondary = `<button id="back-out" class="ghost">${PAGE_VERDICT['send back']}</button>`;
  } else if (a.kind === 'hands') {
    primary = a.check?.running ? `<button class="primary" disabled>Checking…</button>` : `<button id="go" class="primary">Done</button>`;
    secondary = `<button id="back-out" class="ghost">Can't do this</button>`;
  } else if (a.kind === 'do') {
    primary = `<button id="go" class="primary">Done</button>`;
    secondary = `<button id="back-out" class="ghost">Not yet</button>`;
  } else {
    primary = `<button id="go" class="primary">${a.kind === 'look' ? 'Looks good' : 'Yes'}</button>`;
    secondary = `<button id="back-out" class="ghost">${a.kind === 'look' ? 'Needs work' : 'No'}</button>`;
  }
  state.written = written();
  // An option chosen takes the words with it.
  const just = state.written && !state.selected ? `<button id="just" class="ghost just">Send answer</button>` : '';
  dock.innerHTML = secondary + storeButton(a) + just + primary;
  bindStore();
  $('#just')?.addEventListener('click', () => answer('marks'));
  if (a.kind === 'hands') {
    $('#go')?.addEventListener('click', done);
    $('#back-out').onclick = () => answer('send back');
    return;
  }
  $('#go')?.addEventListener('click', () => {
    if (options.length && !state.selected) state.selected = rec.name;
    answer(options.length ? 'pick' : a.kind === 'do' ? 'acknowledge' : 'accept');
  });
  $('#back-out').onclick = () => answer('send back');
}

// What Store answer would store: what was chosen or written so far. A job for the hands is done or sent back.
const storeVerdict = a => a.kind === 'hands' || a.kind === 'completion' || a.status !== 'open' ? null
  : a.questions ? (a.questions.some(grillDone) || written() ? 'grill' : null) : state.selected ? 'pick' : written() ? 'marks' : null;
const storeButton = a => storeVerdict(a) ? '<button id="store" class="ghost" title="Keep it here, and tell nobody yet (Ctrl+S)">Store answer</button>' : '';
const bindStore = () => $('#store')?.addEventListener('click', () => store());
function store() {
  const verdict = current() && storeVerdict(current());
  if (verdict && !state.sending) return answer(verdict, true);
}

// ---- Completion notices: how a root Bead's work ended, which the user closes or sends back ----
function noticeHTML(a) {
  return `<div class="told"><h2>Evidence</h2><p>${esc(a.evidence)}</p><h2>What it taught</h2><p>${esc(a.retro)}</p></div>`;
}
function noticeDock(a, dock) {
  if (a.status !== 'open') { dock.innerHTML = ''; return; }
  dock.innerHTML = `<button id="back-out" class="ghost">Send back</button><button id="go" class="primary">Close work</button>`;
  $('#back-out').onclick = () => answer('send back');
  $('#go').onclick = () => answer('close work');
}

// ---- Hands jobs: the job's folders, and Done runs the check on out/ ----
function handsHTML(a) {
  const l = a.links || {}, c = a.check;
  const link = (href, text) => href ? `<a href="${esc(href)}" target="_blank" rel="noopener">${text} ↗</a>` : '';
  let result = '';
  if (c?.running) result = `<div class="check"><b>Checking out/…</b><p class="quiet">This takes up to a minute.</p></div>`;
  else if (c) {
    const fails = (c.lines || []).filter(x => !x.ok), oks = (c.lines || []).filter(x => x.ok);
    result = `<div class="check ${c.ok ? 'pass' : 'fail'}"><b>${esc(c.ok ? 'Check passed' : 'Check failed')}</b>
      ${c.ok ? '' : fails.length ? `<ul>${fails.map(x => `<li>${esc(x.text)}</li>`).join('')}</ul>` : `<p>${esc(c.summary)}</p>`}
      ${oks.length ? `<details><summary>${oks.length} ${oks.length === 1 ? 'thing' : 'things'} in order</summary><ul>${oks.map(x => `<li>${esc(x.text)}</li>`).join('')}</ul></details>` : ''}
      <p class="quiet">${esc(formatDate(c.at))}</p></div>`;
  }
  return `<div class="job"><span>${link(l.in, 'Download from in/')}</span><span>${link(l.out, 'Upload to out/')}</span><span>${link(l.guide, 'How to')}</span></div>${result}`;
}
function renderHands() {
  const a = current(), box = $('#hands');
  if (!a || !box) return;
  const sig = JSON.stringify([a.check, a.status]);
  if (box.dataset.sig === sig) return;
  box.dataset.sig = sig;
  box.innerHTML = handsHTML(a);
  renderDock();
}
async function done() {
  const id = state.id, round = state.round, comment = $('#reply').value.trim();
  $$('#dock button').forEach(b => b.disabled = true);
  try {
    take(askOf(await call('ask_done', {id, round, comment, via: HERE})));
    await refresh();
  } catch (e) {
    notify(e.message, true);
  }
  renderDock();
}

function choose(name) {
  state.selected = state.selected === name ? null : name;
  $$('[data-option]').forEach(s => {
    const on = s.dataset.option === state.selected;
    s.classList.toggle('picked', on);
    $('.pick', s).setAttribute('aria-pressed', on);
  });
  renderDock();
  saveDraft();
}

// ---- A grilling round: several questions, each picked or written or skipped, sent once ----
const grillDone = (q) => { const g = state.grill[q.id]; return !!(g && (g.pick || (g.comment || '').trim())); };
const recOf = q => (q.options || []).find(o => recommended(q, o));
function grillHTML(a) {
  const open = a.status === 'open' || state.changing;
  const chips = a.questions.map((q, i) => `<a class="gchip ${grillDone(q) ? 'done' : ''}" href="#gq-${q.id}" data-gjump="${q.id}">Q${i + 1}</a>`).join('');
  const prev = previousGrill(a), follows = prev ? a.questions.filter(q => followedUp(a, q)).length : 0;
  const since = prev ? `<p class="gsince">Since round ${prev.round || 1}: ${follows} of these ${a.questions.length} follow up your answers${a.questions.length - follows ? `, ${a.questions.length - follows} new` : ''}.</p>` : '';
  return `<nav class="gnav" id="gnav">${chips}</nav>${since}` + a.questions.map((q, i) => {
    const g = state.grill[q.id] || {};
    const skipped = !open && !grillDone(q);
    return `<section class="gq ${grillDone(q) ? 'done' : ''} ${skipped ? 'skipped' : ''}" id="gq-${q.id}" data-q="${q.id}">
    <header class="gq-head"><span class="gq-n">Q${i + 1}<small>of ${a.questions.length}</small></span><h2>${esc(q.title)}</h2>${skipped ? '<span class="tag gskip">Skipped</span>' : prev && !followedUp(a, q) ? '<span class="tag gnew">New</span>' : ''}</header>
    ${q.question ? `<p class="question">${esc(q.question)}</p>` : ''}
    ${(q.media || []).length ? `<div class="shared">${slides(q.media)}</div>` : ''}
    ${q.recommend ? `<p class="rec"><b>Recommended</b>${esc(q.recommend)}</p>` : ''}
    ${prevHTML(a, q)}
    ${(q.options || []).map(o => `<div class="option gopt ${g.pick === o.name ? 'picked' : ''} ${recommended(q, o) ? 'is-rec' : ''}">
      <button class="pick" data-gpick="${esc(q.id)}" data-name="${esc(o.name)}" aria-pressed="${g.pick === o.name}" ${open ? '' : 'disabled'}><span class="radio"><span>${esc(letter(q, o))}</span></span><span class="oname ${label(q, o).length > 70 ? 'long' : ''}">${recommended(q, o) ? '<span class="tag">Recommended</span>' : ''}${esc(label(q, o))}</span></button>
      ${o.why ? `<p class="why">${esc(o.why)}</p>` : ''}${thumbs(o.media || [])}</div>`).join('')}
    ${open || g.comment ? `<label class="note gwords"><textarea data-gwords="${esc(q.id)}" rows="1" placeholder="${(q.options || []).length ? 'Your words on Q' + (i + 1) + ' (optional)' : 'Your answer to Q' + (i + 1)}" ${open ? '' : 'readonly'}>${esc(g.comment || '')}</textarea></label>` : ''}
  </section>`;
  }).join('');
}
// What a picture shows, small: tap to open it full screen, where it is marked.
function thumbs(items) {
  if (!items.length) return '';
  return `<div class="gthumbs">${items.map(m => {
    const kind = mediaKind(m);
    if (kind === 'html' || kind === 'file') return `<a class="file" href="${esc(mediaURL(m))}" target="_blank" rel="noopener">${esc(m.caption || m.path.split('/').pop())} ↗</a>`;
    const still = kind === 'video' ? `<video src="${esc(mediaURL(m))}#t=0.1" muted playsinline preload="metadata"></video><span class="play">▶</span>` : `<img src="${esc(thumbURL(m))}" alt="${esc(m.caption || '')}" loading="lazy" decoding="async">`;
    return `<figure class="gthumb"><button class="shot" data-view="${esc(m.id)}" aria-label="${esc(m.caption || 'Open full screen')}">${still}<svg class="marks" data-marks="${esc(m.id)}" viewBox="0 0 1000 1000" preserveAspectRatio="none"></svg></button>${m.caption ? `<figcaption>${esc(m.caption)}</figcaption>` : ''}</figure>`;
  }).join('')}</div>`;
}
// The round before, when it was a grill: the question this one follows (by "was" or the same title) and the answer it got.
const previousGrill = a => (a.history || []).slice().reverse().find(r => r.questions);
function followedUp(a, q) {
  const prev = previousGrill(a);
  if (!prev) return null;
  const old = q.was ? prev.questions.find(x => x.id === q.was) : prev.questions.find(x => x.title.trim() === q.title.trim());
  return old ? {round: prev.round || 1, question: old, answer: prev.answer?.answers?.[old.id] || null, on: givenOn(prev.answer)} : null;
}
function grillAnswerText(q, g, on) {
  if (!g || !(g.pick || (g.comment || '').trim())) return 'You skipped it.';
  const o = (q.options || []).find(x => x.name === g.pick);
  return (o ? `You ${g.rec ? 'took the recommendation' : 'picked'} ${letter(q, o)}: ${label(q, o)}${on}.` : `You wrote${on}:`) + (g.comment ? ` “${g.comment}”` : '');
}
function prevHTML(a, q) {
  const f = followedUp(a, q);
  if (!f) return '';
  const same = JSON.stringify([f.question.question, f.question.recommend, (f.question.options || []).map(o => [o.name, o.why])]) === JSON.stringify([q.question, q.recommend, (q.options || []).map(o => [o.name, o.why])]);
  return `<div class="gprev"><small>Round ${f.round}${f.question.title.trim() !== q.title.trim() ? ' · ' + esc(f.question.title) : ''} · ${same ? 'asked again as it was' : 'revised since'}</small>${esc(grillAnswerText(f.question, f.answer, f.on))}</div>`;
}
function grillDock(a, dock) {
  state.written = written();
  if (a.status !== 'open' && !state.changing) {
    dock.innerHTML = `<button id="change" class="ghost wide">Change answers</button>`;
    $('#change').onclick = () => { state.changing = true; renderDetail(a, $('#reply')?.value || ''); };
    return;
  }
  const n = a.questions.filter(grillDone).length, total = a.questions.length;
  const rest = a.questions.filter(q => !grillDone(q) && recOf(q));
  const some = n || written();
  // LGTM the rest: every question not touched takes its recommendation, and the round goes.
  const lgtm = rest.length ? `<button id="grest" class="primary">✓ LGTM the rest</button>` : '';
  const send = some ? `<button id="go" class="${lgtm ? 'ghost' : 'primary'}">Send answer · ${n} of ${total}</button>` : '';
  const start = !some && lgtm ? `<button id="gnext" class="ghost">Start at Q1</button>` : '';
  dock.innerHTML = (start + storeButton(a) + send + lgtm) || `<button class="primary" disabled>Answer a question</button>`;
  bindStore();
  $('#gnext')?.addEventListener('click', () => $('#gq-q1')?.scrollIntoView({behavior: 'smooth'}));
  $('#grest')?.addEventListener('click', () => { rest.forEach(q => state.grill[q.id] = {pick: recOf(q).name, comment: state.grill[q.id]?.comment || '', rec: true}); answer('grill'); });
  $('#go')?.addEventListener('click', () => answer('grill'));
}
function refreshGrill() {
  const a = current();
  $$('.gq').forEach(sec => {
    const q = a.questions.find(x => x.id === sec.dataset.q), g = state.grill[q.id] || {};
    sec.classList.toggle('done', grillDone(q));
    $$('.gopt', sec).forEach(card => { const b = $('.pick', card), on = b.dataset.name === g.pick; card.classList.toggle('picked', on); b.setAttribute('aria-pressed', on); });
  });
  $$('.gchip').forEach(c => c.classList.toggle('done', grillDone(a.questions.find(q => q.id === c.dataset.gjump))));
  renderDock();
  saveDraft();
}
function bindGrill() {
  $$('[data-gpick]').forEach(b => b.onclick = () => {
    const id = b.dataset.gpick, g = state.grill[id] || {comment: ''};
    state.grill[id] = {...g, pick: g.pick === b.dataset.name ? null : b.dataset.name};
    refreshGrill();
  });
  $$('[data-gwords]').forEach(t => { grow(t); t.oninput = () => { grow(t); const id = t.dataset.gwords; state.grill[id] = {...(state.grill[id] || {pick: null}), comment: t.value}; refreshGrill(); }; });
  $$('[data-gjump]').forEach(c => c.onclick = e => { e.preventDefault(); $('#gq-' + c.dataset.gjump)?.scrollIntoView({behavior: 'smooth'}); });
}

function bindDetail() {
  if (current()?.questions) bindGrill();
  $('#back').onclick = () => { document.body.classList.remove('viewing'); renderInbox(); };
  $('#prev').onclick = () => step(-1);
  $('#next').onclick = () => step(1);
  $('#reply').oninput = e => { grow(e.target); saveDraft(); syncDock(); };
  grow($('#reply'));
  $$('[data-pick]').forEach(b => b.onclick = () => choose(b.dataset.pick));
  $$('[data-view]').forEach(b => b.onclick = () => openViewer(b.dataset.view));
  renderStoredOn(current());
  $('#comment').onclick = comment;
  $('#copy-export').onclick = copyExport;
  // Pictures side by side: swipe or scroll them, or click the pager or the arrows.
  $$('.slider').forEach(slider => {
    const s = $('.slides', slider), pager = slider.nextElementSibling, n = s.children.length;
    const at = () => Math.round(s.scrollLeft / s.clientWidth);
    const go = i => s.scrollTo({left: Math.max(0, Math.min(n - 1, i)) * s.clientWidth, behavior: 'smooth'});
    // Each picture keeps its own height: the row follows the one in view, so a short one never floats over empty space.
    const fit = () => { const cur = s.children[at()]; if (cur) s.style.height = cur.offsetHeight + 'px'; };
    const watch = new ResizeObserver(fit);
    [...s.children].forEach(slide => watch.observe(slide));
    const show = () => {
      fit();
      const i = at();
      $$('button', pager).forEach((d, k) => d.classList.toggle('on', k === i));
      $('.prev', slider).disabled = i === 0; $('.next', slider).disabled = i === n - 1;
    };
    s.addEventListener('scroll', show, {passive: true});
    $$('button', pager).forEach(d => d.onclick = () => go(+d.dataset.slide));
    $$('.nav', slider).forEach(b => b.onclick = () => go(at() + +b.dataset.step));
    show();
  });
  $$('.shot img').forEach(img => img.addEventListener('load', renderMarks));
}
function syncDock() { if (written() !== state.written) renderDock(); }
function grow(t) {
  t.style.height = 'auto'; t.style.height = Math.min(t.scrollHeight + 2, 240) + 'px';
  // The box being written in grows downward: the page follows, so its last line stays above the dock
  // (and above the on-screen keyboard, which the visual viewport ends at).
  if (document.activeElement !== t) return;
  const v = window.visualViewport, dock = $('#dock')?.getBoundingClientRect();
  const floor = Math.min(dock?.height ? dock.top : innerHeight, v ? v.offsetTop + v.height : innerHeight);
  const over = t.getBoundingClientRect().bottom + 12 - floor;
  if (over > 0) (matchMedia('(max-width: 899px)').matches ? window : $('#detail')).scrollBy(0, over);
}
function step(d) {
  const list = listed(), i = list.findIndex(x => x.id === state.id), next = list[i + d];
  if (next) openAsk(next.id);
}

// What a mark on round `r` says, in a line; with `where`, for whoever does not see it drawn.
function markSays(m, r, where = false) {
  const name = isTextMark(m) ? MARK_NAME[m.kind] : m.kind === 'stamp' ? STAMP_NAME[m.stamp] || m.kind : m.kind;
  if (isTextMark(m)) {
    const quote = m.quote || (r.doc?.text || '').slice(m.start, m.end);
    return `${name}: “${where ? quote : clip(quote, 140)}”${m.text ? (m.kind === 'rewrite' ? ' → ' : ' · ') + m.text : ''}`;
  }
  const on = mediaList(r).find(it => it.id === m.media), [x, y] = m.points?.[0] || [];
  const at = where && y !== undefined ? `, ${Math.round(x * 100)}% from the left and ${Math.round(y * 100)}% from the top` : '';
  return `${on?.path ? on.path.split('/').pop() : m.media} · ${name}${m.time !== undefined ? ' at ' + time(m.time) : ''}${at}${m.text ? ': ' + m.text : ''}`;
}
function roundHistory(a) {
  return (a.history || []).slice().reverse().map(r => {
    const mine = unsentMarks(readDraft(draftKey(a.id, r.round)));
    const media = mediaList(r).map(m => {
      const u = mediaURL(m, r.round, a.id);
      const marks = [...(r.marks || []), ...mine].filter(mark => mark.media === m.id);
      return mediaKind(m) === 'image' ? `<div class="old-shot"><img loading="lazy" src="${esc(u)}" alt=""><svg viewBox="0 0 1000 1000" preserveAspectRatio="none">${marks.map(mark => svgMark(mark, 1, imageMarks([...(r.marks || []), ...mine]))).join('')}</svg></div>` : `<a href="${esc(u)}" target="_blank" rel="noopener">${esc(m.path)}</a>`;
    }).join('');
    return `<details class="round-history"><summary>Round ${r.round || 1} · ${esc(r.title)} · ${esc(r.status)}</summary><p class="question">${esc(r.question || r.title)}</p>${r.recommend ? `<p class="quiet">Recommended: ${esc(r.recommend)}</p>` : ''}${(r.options || []).map(o => `<p class="quiet">${esc(o.name)}: ${esc(o.why)}</p>`).join('')}${media}${r.answer ? `<div class="answered"><b>${esc(verdictWord(r, r.answer.verdict))} ${esc((r.answer.options || []).join(', ') + givenOn(r.answer))}</b><p>${esc(r.answer.comment)}</p></div>` : ''}${r.doc ? `<p class="quiet">${esc(r.doc.name)}, as posted in round ${r.round || 1}</p>` : ''}${(r.marks || []).map(m => `<p class="quiet">${esc(markSays(m, r))}</p>`).join('')}${mine.map(m => `<p class="quiet">Not sent · ${esc(markSays(m, r))}</p>`).join('')}${(r.comments || []).map(c => `<div class="comment"><b>${esc(speaker(c))}</b><p>${esc(c.text)}</p></div>`).join('')}</details>`;
  }).join('');
}

// ---- Answering ----
// Says that an answer is saved once the desk has said so, and keeps every word when it has not.
async function answer(verdict, isStored = false) {
  const round = state.round, id = state.id, from = state.from, key = draftKey(), comment = $('#reply').value.trim(), a = current();
  if (verdict === 'send back' && !comment && !(a?.doc && textMarks().length) && !(a?.kind === 'completion' && state.marks.length)) {
    const r = $('#reply');
    r.focus();
    r.classList.remove('want'); void r.offsetWidth; r.classList.add('want');
    notify(a?.doc ? 'Mark the page or write a word at the bottom, then tap again.' : 'Say what should change, then tap again.');
    return;
  }
  if (verdict === 'grill' && !a.questions.some(grillDone) && !written()) { notify('Answer a question, mark something or write a word first.'); return; }
  if (verdict === 'marks' && !written()) { notify('Mark something or write a word first.'); return; }
  if (state.pending) saveNote();
  if (verdict === 'close work') return closeWork(a, comment);
  const order = visible().map(a => a.id);
  const list = files(), options = verdict === 'pick' ? [state.selected] : [];
  const answers = verdict === 'grill' ? Object.fromEntries(a.questions.filter(grillDone).map(q => [q.id, state.grill[q.id]])) : {};
  state.sending = true;
  $('.ask').inert = true;
  $$('#dock button, #files button, #files input').forEach(b => b.disabled = true);
  try {
    // Those a comment is taking with it are settled first.
    while (markPromise) await markPromise.catch(() => {});
    const {marks, base, dirty} = structuredClone(isShown(key) ? {marks: state.marks, base: state.base, dirty: state.dirty} : readDraft(key) || {marks: a.marks});
    const attachments = await sendFiles(list), said = {id, round, verdict, options, comment, answers, attachments, stored: from};
    // Marks on the ask are for its agent to see: stored ones stay with the answer, and those sent go in its one request.
    if (isStored) state.stored.set(id, await call('stored_save', {...said, marks: sentMarks(marks, a)}));
    else {
      await sendAnswer(a, said, dirty ? marks : null, base);
      state.stored.delete(id);
    }
  } catch (e) {
    state.sending = false;
    notify((isStored ? 'Not stored: ' : 'Not saved: ') + e.message, true);
    if (isShown(key)) { $('.ask').inert = false; renderFiles(); renderDock(); }
    // What was stored elsewhere is shown beside what is written here. Pressed with nothing written, it is a draft all the same: another press must not send words that came in after the first.
    if (e.code === 'stored_changed') {
      if (isShown(key)) { state.clean = null; saveDraft(); }
      readStored().catch(() => {});
    }
    refresh().catch(() => {});
    return;
  }
  state.sending = false;
  dropDrafts(id, round);
  state.files.delete(key);
  notify(isStored ? 'Stored.' : 'Saved.');
  const at = order.indexOf(id);
  const isStill = isShown(key);
  if (isStill) state.id = null;
  try { await refresh(); } catch { state.asks = state.asks.map(a => a.id === id ? {...a, status: 'answered'} : a); renderInbox(); }
  // Another was opened meanwhile: it stays.
  if (!isStill || state.id) return;
  const next = visible().find(a => order.indexOf(a.id) > at) || visible()[0];
  if (state.archive) await openAsk(id);
  else await openNext(next);
}
// The marks go with the answer when they are not those the ask has.
function sendAnswer(a, said, marks, base) {
  const given = {...said, via: HERE};
  return marks ? markAsk(a, marks, JSON.parse(base), 'ask_answer', given) : call('ask_answer', given);
}
// Closes the work a notice tells of once that can no longer be undone. One the desk refuses waits again, with all that was written on it.
async function closeWork(a, comment) {
  const id = a.id, round = state.round, key = draftKey(), list = files(), base = state.base;
  const marks = state.dirty ? structuredClone(state.marks) : null;
  const order = visible().map(a => a.id);
  const back = () => { state.closing.delete(id); renderInbox(); };
  offerUndo('Work closed.', async () => {
    try {
      const attachments = await sendFiles(list);
      await sendAnswer(a, {id, round, verdict: 'close work', options: [], comment, answers: {}, attachments}, marks, base);
      dropDrafts(id, round);
      state.files.delete(key);
      await refresh().catch(() => { state.asks = state.asks.map(a => a.id === id ? {...a, status: 'answered'} : a); });
    } catch (e) { notify(`${id} is not closed: ${e.message}`, true); }
    back();
  }, () => { back(); openAsk(id); });
  saveDraft();
  state.closing.add(id);
  state.id = null;
  renderInbox();
  await openNext(visible().find(a => order.indexOf(a.id) > order.indexOf(id)) || visible()[0]);
}
async function openNext(next) {
  if (next) return openAsk(next.id);
  document.body.classList.remove('viewing');
  renderInbox();
  renderEmpty();
}

async function comment() {
  const round = state.round, id = state.id, key = draftKey(), text = $('#reply').value.trim();
  if (!text) { $('#reply').focus(); notify('Write the comment first.'); return; }
  try {
    await persistMarks();
    await call('ask_comment', {id, round, text});
    // What was written since is another comment.
    const rest = now => now.trim() === text ? '' : now;
    if (isShown(key)) { $('#reply').value = rest($('#reply').value); saveDraft(); }
    else editDraft(key, draft => draft.text = rest(draft.text));
    notify('Comment added.');
    await refresh();
    if (isShown(key)) $('.more').open = true;
  } catch (e) {
    notify(e.message, true);
  }
}

async function copyExport() {
  try {
    const {text} = await call('ask_read', {id: state.id});
    await copy(text);
    notify('Copied.');
  } catch (e) {
    notify('Not copied: ' + e.message, true);
  }
}

// A browser gives its clipboard only to a page that came over HTTPS or from this machine.
async function copy(text) {
  if (navigator.clipboard) return navigator.clipboard.writeText(text);
  const box = Object.assign(document.createElement('textarea'), {value: text});
  document.body.append(box);
  box.select();
  const done = document.execCommand('copy');
  box.remove();
  if (!done) throw Error('the browser did not allow it');
}

// ---- Marks ----
const STAMP_GLYPH = {keep: '\u2665', lose: '\u2715', unclear: '?'};
const STAMP_NAME = {keep: 'Keep', lose: 'Lose', unclear: 'Unclear'};
function svgMark(m, ratio = 1, marks = imageMarks()) {
  const ps = (m.points || []).map(p => [p[0] * 1000, p[1] * 1000 * ratio]);
  if (!ps.length) return '';
  const [x, y] = ps[0], c = esc(m.color || '#f2b85c');
  let shape = '';
  const stroke = `stroke="${c}" stroke-width="3" vector-effect="non-scaling-stroke" fill="none" stroke-linecap="round" stroke-linejoin="round"`;
  if (m.kind === 'ink' || m.kind === 'pen') shape = ps.length > 1 ? `<polyline points="${ps.map(p => p.join(',')).join(' ')}" ${stroke}/>` : `<circle cx="${x}" cy="${y}" r="4" fill="${c}"/>`;
  else if (m.kind === 'arrow') { const [ex, ey] = ps[1] || ps[0], an = Math.atan2(ey - y, ex - x), l = 22; shape = `<path d="M ${x} ${y} L ${ex} ${ey} M ${ex - l * Math.cos(an - .5)} ${ey - l * Math.sin(an - .5)} L ${ex} ${ey} L ${ex - l * Math.cos(an + .5)} ${ey - l * Math.sin(an + .5)}" ${stroke}/>`; }
  else if (m.kind === 'box' || m.kind === 'region') { const [ex, ey] = ps[1] || ps[0]; shape = `<rect x="${Math.min(x, ex)}" y="${Math.min(y, ey)}" width="${Math.abs(ex - x)}" height="${Math.abs(ey - y)}" ${stroke}/>`; }
  // A stamp from the Desk app: keep, lose or unclear at the spot, numbered beside it.
  else if (m.kind === 'stamp') shape = `<text x="${x}" y="${y + 14}" text-anchor="middle" font-family="system-ui" font-size="44" font-weight="700" fill="${c}" stroke="#101215" stroke-width="2" paint-order="stroke">${STAMP_GLYPH[m.stamp] || '?'}</text>`;
  const n = marks.findIndex(mark => mark.id === m.id) + 1;
  if (m.kind === 'pin' || m.kind === 'text' || m.text || m.kind === 'stamp') {
    const [bx, by] = m.kind === 'pin' || m.kind === 'text' ? [x, y] : [Math.min(975, x + 18), Math.max(20, y - 14)];
    shape += `<circle cx="${bx}" cy="${by}" r="15" fill="${c}" stroke="#101215" stroke-width="3"/><text x="${bx}" y="${by + 6}" text-anchor="middle" font-family="system-ui" font-size="17" font-weight="700" fill="#101215">${n || '+'}</text>`;
  }
  return `<g>${shape}</g>`;
}
function drawMarks(svg, id, el) {
  const w = el?.clientWidth || 1, h = el?.clientHeight || 1, ratio = h / w;
  const v = el?.tagName === 'VIDEO' ? el : null;
  svg.setAttribute('viewBox', `0 0 1000 ${1000 * ratio}`);
  const list = state.marks.filter(m => m.media === id && (!v || m.time === undefined || Math.abs(v.currentTime - m.time) < .15));
  if (viewer?.draft && viewer.draft.media === id) list.push(viewer.draft);
  svg.innerHTML = list.map(m => svgMark(m, ratio)).join('');
}
function renderMarks() {
  $$('svg[data-marks]').forEach(svg => drawMarks(svg, svg.dataset.marks, svg.previousElementSibling?.tagName === 'SPAN' ? svg.parentElement.querySelector('video') : svg.previousElementSibling));
  if (viewer) drawViewerMarks();
  renderPaper();
  const box = $('#marks-list');
  if (!box) return;
  const marks = imageMarks();
  box.innerHTML = marks.map((m, i) => `<div><button class="num" data-goto="${esc(m.media)}">${i + 1}</button><span>${esc(m.kind === 'stamp' ? STAMP_NAME[m.stamp] + (m.text ? ': ' + m.text : '') : m.text || (m.kind === 'pin' ? 'Pin' : 'Drawing'))}${m.time !== undefined ? ' · ' + time(m.time) : ''}</span><button class="x" data-del="${esc(m.id)}" aria-label="Delete mark ${i + 1}">×</button></div>`).join('')
    + (marks.length && state.dirty ? '<small>Sent with your answer.</small>' : '');
  syncDock();
  $$('[data-del]', box).forEach(b => b.onclick = () => { state.marks = state.marks.filter(m => m.id !== b.dataset.del); changed(); });
  $$('[data-goto]', box).forEach(b => b.onclick = () => openViewer(b.dataset.goto));
}
function changed() {
  state.dirty = true;
  renderMarks();
  saveDraft();
}
// What was done to `base` here, done to what it has become elsewhere: marks made, changed and removed, each by its id.
function merged(base, there, here) {
  const by = marks => new Map(marks.map(m => [m.id, JSON.stringify(m)]));
  const was = by(base), now = by(there), own = by(here);
  const isMine = m => was.get(m.id) !== own.get(m.id);
  return [...there.filter(m => own.has(m.id) || !was.has(m.id)).map(m => own.has(m.id) && isMine(m) ? here.find(x => x.id === m.id) : m),
    ...here.filter(m => !now.has(m.id) && isMine(m))];
}
// Puts marks on the round of `a`, with the answer or alone. Until an answer or a comment goes with them they are only in its draft, as its words are: on the ask its agent would see them.
async function markAsk(a, marks, base, command = 'ask_mark', answer = {}) {
  const id = a.id, round = a.round || 1;
  for (let revision = a.revision, tries = 0; ; tries++) {
    try {
      return askOf(await call(command, {...answer, id, round, revision, marks: sentMarks(marks, a)}));
    } catch (e) {
      if (e.code !== 'ask_changed' || tries === 3) throw e;
      const now = await read(id);
      if ((now.round || 1) !== round) throw Error('a new round of this ask has come');
      marks = merged(base, now.marks, marks);
      base.splice(0, base.length, ...now.marks);
      revision = now.revision;
    }
  }
}
// Saves until none of the marks shown is unsaved, one save at a time.
let markPromise = null;
async function persistMarks() {
  // One that fails leaves its marks unsaved, to be tried again here.
  while (markPromise) await markPromise.catch(() => {});
  if (!state.dirty) return;
  const key = draftKey(), marks = structuredClone(state.marks);
  state.saving = key;
  state.dirty = false;
  markPromise = (async () => {
    try {
      const saved = await markAsk(current(), marks, JSON.parse(state.base));
      const base = JSON.stringify(saved.marks);
      state.saving = null;
      if (isShown(key)) {
        Object.assign(state, {marks: merged(marks, saved.marks, state.marks), base});
        take(current().revision > saved.revision ? current() : saved);
      } else editDraft(key, draft => {
        draft.marks = merged(marks, saved.marks, draft.marks);
        Object.assign(draft, {base, dirty: JSON.stringify(draft.marks) !== base});
      });
    } catch (e) {
      if (isShown(key)) state.dirty = true;
      throw e;
    } finally {
      state.saving = null;
      markPromise = null;
      if (isShown(key)) { renderMarks(); saveDraft(); }
    }
  })();
  await markPromise;
  if (state.dirty && isShown(key)) return persistMarks();
}

// ---- The viewer: full screen, zoom, swipe, mark ----
function openViewer(mediaId) {
  const a = current();
  const items = mediaList(a).filter(m => ['image', 'video'].includes(mediaKind(m)));
  const index = Math.max(0, items.findIndex(m => m.id === mediaId));
  viewer = {items, index, zoom: 1, tool: null, draft: null, pointers: new Map()};
  $('#viewer').hidden = false;
  document.body.classList.add('locked');
  history.pushState({viewer: true}, '', location.hash);
  renderViewer();
}
function closeViewer(fromHistory = false) {
  if (!viewer) return;
  if (state.pending) saveNote();
  viewer = null;
  $('#viewer').hidden = true;
  $('#viewer').innerHTML = '';
  document.body.classList.remove('locked');
  if (!fromHistory && history.state?.viewer) history.back();
  renderMarks();
}
function optionOf(m) {
  return (current()?.options || []).find(o => (o.media || []).some(x => x.id === m.id));
}
function questionOf(m) {
  return (current()?.questions || []).findIndex(q => mediaList(q).some(x => x.id === m.id));
}
function renderViewer() {
  const m = viewer.items[viewer.index], kind = mediaKind(m), u = mediaURL(m), o = optionOf(m);
  $('#viewer').innerHTML = `
<div class="vbar"><button id="vclose" aria-label="Close">✕</button><span class="vtitle">${esc(questionOf(m) >= 0 ? 'Q' + (questionOf(m) + 1) + (m.caption ? ': ' + clip(m.caption, 30) : '') : o ? letter(current(), o) + ': ' + clip(label(current(), o), 30) : 'Shared')} · ${viewer.index + 1}/${viewer.items.length}</span>
<button id="vpin" class="${viewer.tool === 'pin' ? 'on' : ''}" aria-label="Pin a note">● Pin</button><button id="vink" class="${viewer.tool === 'ink' ? 'on' : ''}" aria-label="Draw">✎ Draw</button><button id="vzoom" aria-label="Zoom">${viewer.zoom > 1 ? '−' : '+'}</button></div>
<div class="stage ${viewer.tool ? 'marking' : ''}" id="stage"><div class="canvas" id="canvas">${kind === 'video' ? `<video src="${esc(u)}" controls playsinline muted></video>` : `<img src="${esc(u)}" alt="" draggable="false">`}<svg id="vmarks" viewBox="0 0 1000 1000" preserveAspectRatio="none"></svg></div></div>
<button class="vnav prev" id="vprev" ${viewer.index ? '' : 'hidden'} aria-label="Previous image">‹</button><button class="vnav next" id="vnext" ${viewer.index < viewer.items.length - 1 ? '' : 'hidden'} aria-label="Next image">›</button>
<div class="sheet" id="sheet" hidden><input id="note" placeholder="What should the agent notice here?" enterkeyhint="done"><button id="note-ok" class="primary">Save</button></div>`;
  $('#vclose').onclick = () => closeViewer();
  $('#vprev').onclick = () => moveViewer(-1);
  $('#vnext').onclick = () => moveViewer(1);
  $('#vpin').onclick = () => { viewer.tool = viewer.tool === 'pin' ? null : 'pin'; renderViewer(); };
  $('#vink').onclick = () => { viewer.tool = viewer.tool === 'ink' ? null : 'ink'; renderViewer(); };
  $('#vzoom').onclick = () => setZoom(viewer.zoom > 1 ? 1 : 2.5);
  const el = $('#canvas img, #canvas video');
  el.addEventListener('load', fitViewer);
  el.addEventListener('loadedmetadata', fitViewer);
  el.addEventListener('timeupdate', drawViewerMarks);
  const stage = $('#stage');
  stage.addEventListener('pointerdown', vDown);
  stage.addEventListener('pointermove', vMove);
  stage.addEventListener('pointerup', vUp);
  stage.addEventListener('pointercancel', vCancel);
  stage.addEventListener('dblclick', e => { if (!viewer.tool) setZoom(viewer.zoom > 1 ? 1 : 2.5, e); });
  $('#note-ok').onclick = saveNote;
  $('#note').onkeydown = e => { if (e.key === 'Enter') { e.preventDefault(); saveNote(); } };
  fitViewer();
}
// At zoom 1 the whole picture or clip fits on screen. A tall page (a long screenshot) fills the
// width instead and scrolls from its top.
function fitViewer() {
  const stage = $('#stage'), canvas = $('#canvas'), el = $('#canvas img, #canvas video');
  if (!stage || !el) return;
  const w = el.naturalWidth || el.videoWidth, h = el.naturalHeight || el.videoHeight;
  const sw = stage.clientWidth, sh = stage.clientHeight;
  let base = sw;
  if (w && h) base = el.tagName === 'IMG' && w / h < .6 ? sw : Math.min(sw, sh * w / h);
  canvas.style.width = Math.floor(base * viewer.zoom) + 'px';
  drawViewerMarks();
}
function moveViewer(d) {
  if (state.pending) saveNote();
  const i = viewer.index + d;
  if (i < 0 || i >= viewer.items.length) return;
  viewer.index = i;
  viewer.zoom = 1;
  renderViewer();
}
function setZoom(z, e) {
  const stage = $('#stage');
  const r = stage.getBoundingClientRect();
  const fx = e ? (e.clientX - r.left + stage.scrollLeft) / stage.scrollWidth : .5;
  const fy = e ? (e.clientY - r.top + stage.scrollTop) / stage.scrollHeight : 0;
  viewer.zoom = Math.max(1, Math.min(5, z));
  fitViewer();
  $('#vzoom').textContent = viewer.zoom > 1 ? '−' : '+';
  stage.scrollLeft = fx * stage.scrollWidth - (e ? e.clientX - r.left : r.width / 2);
  stage.scrollTop = fy * stage.scrollHeight - (e ? e.clientY - r.top : 0);
  drawViewerMarks();
}
function drawViewerMarks() {
  if (!viewer) return;
  const svg = $('#vmarks'), el = $('#canvas img, #canvas video');
  if (svg && el) drawMarks(svg, viewer.items[viewer.index].id, el);
}
function vPoint(e) {
  const r = $('#canvas img, #canvas video').getBoundingClientRect();
  return [Math.max(0, Math.min(1, (e.clientX - r.left) / r.width)), Math.max(0, Math.min(1, (e.clientY - r.top) / r.height))];
}
let swipe = null;
function vDown(e) {
  viewer.pointers.set(e.pointerId, {x: e.clientX, y: e.clientY});
  if (viewer.pointers.size === 2) {
    // Two fingers always zoom, even while marking.
    viewer.draft = null;
    const [p, q] = [...viewer.pointers.values()];
    viewer.pinch = {d: Math.hypot(p.x - q.x, p.y - q.y), zoom: viewer.zoom};
    return;
  }
  if (viewer.tool) {
    e.preventDefault();
    $('#stage').setPointerCapture(e.pointerId);
    const v = $('#canvas video');
    if (v) v.pause();
    viewer.draft = {id: crypto.randomUUID?.() || 'mark-' + Date.now() + '-' + Math.random().toString(36).slice(2), media: viewer.items[viewer.index].id, kind: viewer.tool, color: '#f2b85c', points: [vPoint(e)], text: '', ...(v ? {time: Math.round(v.currentTime * 1000) / 1000} : {})};
    drawViewerMarks();
  } else if (viewer.zoom === 1) swipe = {x: e.clientX, y: e.clientY, t: Date.now()};
}
function vMove(e) {
  if (viewer.pointers.has(e.pointerId)) viewer.pointers.set(e.pointerId, {x: e.clientX, y: e.clientY});
  if (viewer.pinch && viewer.pointers.size === 2) {
    const [p, q] = [...viewer.pointers.values()];
    const z = viewer.pinch.zoom * Math.hypot(p.x - q.x, p.y - q.y) / viewer.pinch.d;
    setZoom(z, {clientX: (p.x + q.x) / 2, clientY: (p.y + q.y) / 2});
    return;
  }
  if (viewer.draft && viewer.draft.kind === 'ink') {
    (e.getCoalescedEvents?.() || [e]).forEach(ev => viewer.draft.points.push(vPoint(ev)));
    drawViewerMarks();
  }
}
function vUp(e) {
  viewer.pointers.delete(e.pointerId);
  if (viewer.pinch) { if (!viewer.pointers.size) viewer.pinch = null; return; }
  if (viewer.draft) {
    const m = viewer.draft;
    viewer.draft = null;
    state.marks.push(m);
    changed();
    editNote(m);
    return;
  }
  if (swipe) {
    const dx = e.clientX - swipe.x, dy = e.clientY - swipe.y;
    if (Math.abs(dx) > 60 && Math.abs(dx) > 2 * Math.abs(dy) && Date.now() - swipe.t < 600) moveViewer(dx < 0 ? 1 : -1);
    swipe = null;
  }
}
function vCancel(e) {
  viewer.pointers.delete(e.pointerId);
  viewer.pinch = null;
  viewer.draft = null;
  swipe = null;
  drawViewerMarks();
}
function editNote(m) {
  state.pending = m;
  $('#sheet').hidden = false;
  $('#note').value = m.text || '';
  $('#note').focus();
}
function saveNote() {
  const m = state.pending;
  state.pending = null;
  if (!m) return;
  const target = state.marks.find(x => x.id === m.id);
  if (target) target.text = ($('#note')?.value || '').trim();
  if ($('#sheet')) $('#sheet').hidden = true;
  changed();
}

// ---- Paper: a document to read and mark up like a graded paper ----
// The desk renders the Markdown itself so every run of text knows where it sits in the source:
// <span data-o="N"> holds exactly source.slice(N, N + length) (data-p: the previous round's text).
// Taps, selections and marks convert between the page and the source through these runs, so a
// mark's quote and offsets are always the agent's own text.
const TEXT_MARKS = ['tick', 'strike', 'rewrite', 'note'];
const MARK_NAME = {tick: 'Right', strike: 'Cut', rewrite: 'Rewrite', note: 'Note'};
const isTextMark = m => TEXT_MARKS.includes(m.kind);
const imageMarks = (marks = state.marks) => marks.filter(m => !isTextMark(m));
const textMarks = (marks = state.marks) => marks.filter(isTextMark).sort((x, y) => x.start - y.start || x.end - y.end);
// The innermost mark under a tap, so a tap on marked text is a tap on its mark.
const markAt = (marks, at) => textMarks(marks).filter(m => at >= m.start && at < m.end).sort((x, y) => (x.end - x.start) - (y.end - y.start))[0];
// One verdict per passage: a tick, cut or rewrite on exactly the same words replaces the one there;
// a note is a word beside them and only replaces an earlier note.
const placeMark = (marks, mark) => [...marks.filter(m => !isTextMark(m) || m.start !== mark.start || m.end !== mark.end || (m.kind === 'note') !== (mark.kind === 'note')), mark];
const paper = {passage: null, writing: null, changes: true, sig: '', ignoreClick: false, mouse: false, observer: null};

// Markdown blocks: headings, paragraphs, list items, quotes, code, tables and rules, each with the
// source ranges of its text (segs). Enough for agents' docs; anything else reads as a paragraph.
const LIST = /^(\s*)([-*+]|\d{1,9}[.)])(\s+|$)/;
const TABLE = /^\s*\|.*\|\s*$/;
const RULE = /^\s{0,3}([-*_])(\s*\1){2,}\s*$/;
const startsBlock = t => /^\s{0,3}(#{1,6}(\s|$)|`{3,}|~{3,}|>)/.test(t) || RULE.test(t) || TABLE.test(t);
function mdBlocks(src) {
  const lines = [];
  let at = 0;
  for (const text of src.split('\n')) { lines.push({text, s: at, e: at + text.length}); at += text.length + 1; }
  const blocks = [], blank = i => !lines[i].text.trim();
  let i = 0, m;
  while (i < lines.length) {
    const l = lines[i], t = l.text;
    if (blank(i)) { i++; continue; }
    if ((m = /^\s{0,3}(`{3,}|~{3,})/.exec(t))) {
      let j = i + 1;
      while (j < lines.length && !lines[j].text.trimStart().startsWith(m[1])) j++;
      const s = i + 1 < lines.length ? lines[i + 1].s : l.e, e = j > i + 1 ? lines[j - 1].e : s;
      blocks.push({type: 'code', s: l.s, e: lines[Math.min(j, lines.length - 1)].e, segs: e > s ? [[s, e]] : []});
      i = j + 1;
    } else if ((m = /^\s{0,3}(#{1,6})(\s+|$)/.exec(t))) {
      const end = t.replace(/\s+#+\s*$/, '').trimEnd().length;
      blocks.push({type: 'h', level: m[1].length, s: l.s, e: l.e, segs: end > m[0].length ? [[l.s + m[0].length, l.s + end]] : []});
      i++;
    } else if (RULE.test(t)) {
      blocks.push({type: 'hr', s: l.s, e: l.e, segs: []});
      i++;
    } else if (/^\s{0,3}>/.test(t)) {
      const segs = [];
      for (; i < lines.length && /^\s{0,3}>/.test(lines[i].text); i++) {
        const q = /^\s{0,3}>\s?/.exec(lines[i].text)[0].length;
        if (lines[i].e > lines[i].s + q) segs.push([lines[i].s + q, lines[i].e]);
      }
      blocks.push({type: 'quote', s: l.s, e: lines[i - 1].e, segs});
    } else if (TABLE.test(t)) {
      const rows = [];
      for (; i < lines.length && TABLE.test(lines[i].text); i++) {
        const r = lines[i];
        if (/^\s*\|[\s:|-]+\|\s*$/.test(r.text)) continue;
        const bars = [...r.text.matchAll(/\|/g)].map(x => x.index).filter(k => r.text[k - 1] !== '\\'), cells = [];
        for (let k = 0; k + 1 < bars.length; k++) {
          let a = bars[k] + 1, b = bars[k + 1];
          while (a < b && /\s/.test(r.text[a])) a++;
          while (b > a && /\s/.test(r.text[b - 1])) b--;
          cells.push([r.s + a, r.s + b]);
        }
        rows.push(cells);
      }
      blocks.push({type: 'table', s: l.s, e: lines[i - 1].e, rows, segs: rows.flat()});
    } else {
      const item = LIST.exec(t), indent = t.length - t.trimStart().length;
      const s = item ? l.s + item[0].length : l.s + indent;
      let e = l.e;
      for (i++; i < lines.length && !blank(i) && !startsBlock(lines[i].text) && !LIST.test(lines[i].text); i++) e = lines[i].e;
      const prev = blocks[blocks.length - 1];
      if (item) blocks.push({type: 'li', marker: item[2], depth: Math.floor(item[1].replace(/\t/g, '    ').length / 2), s: l.s, e, segs: e > s ? [[s, e]] : []});
      else if (indent >= 2 && prev?.type === 'li') blocks.push({type: 'li', marker: '', depth: prev.depth, s: l.s, e, segs: [[s, e]]});
      else blocks.push({type: 'p', s: l.s, e, segs: [[s, e]]});
    }
  }
  return blocks;
}

// Inline Markdown. Delimiters are dropped; everything between them stays a source-mapped run.
const INLINE = [
  ['esc', /\\([!-/:-@[-`{-~])/g],
  ['code', /`([^`\n]+)`/g],
  ['link', /!?\[([^\]\n]+)\]\(([^()\s]*)(?:\s+"[^"\n]*")?\)/g],
  ['strong', /\*\*(?=\S)([\s\S]*?\S)\*\*/g, 2],
  ['strong', /__(?=\S)([\s\S]*?\S)__(?![\p{L}\p{N}])/gu, 2],
  ['s', /~~(?=\S)([\s\S]*?\S)~~/g, 2],
  ['em', /\*(?=[^\s*])([\s\S]*?[^\s*])\*(?!\*)/g, 1],
  ['em', /(?<![\p{L}\p{N}_])_(?=\S)([\s\S]*?\S)_(?![\p{L}\p{N}_])/gu, 1],
];
function inlineHTML(src, s, e, run) {
  const text = src.slice(0, e);
  let html = '', pos = s;
  while (pos < e) {
    let best = null;
    for (const [tag, re, d] of INLINE) {
      re.lastIndex = pos;
      const m = re.exec(text);
      if (m && (!best || m.index < best.m.index)) best = {tag, m, d};
    }
    if (!best) break;
    const {tag, m, d} = best, a = m.index, z = a + m[0].length;
    html += run(pos, a);
    if (tag === 'esc') html += run(a + 1, z);
    else if (tag === 'code') html += `<code>${run(a + 1, z - 1)}</code>`;
    else if (tag === 'link') { const b = a + (m[0][0] === '!' ? 2 : 1); html += `<span class="md-a">${inlineHTML(src, b, b + m[1].length, run)}</span>`; }
    else html += `<${tag}>${inlineHTML(src, a + d, z - d, run)}</${tag}>`;
    pos = z;
  }
  return html + run(pos, e);
}

// The sheet's HTML. widgets sit at a source offset (deleted text, a rewrite written in, a note's
// number); notes follow the block their passage ends in; ins ranges get the "new text" wash.
function docHTML(src, {attr = 'o', base = 0, ins = [], widgets = [], notes = []} = {}) {
  widgets = widgets.slice().sort((x, y) => x.at - y.at || (x.order || 0) - (y.order || 0));
  notes = notes.slice().sort((x, y) => x.at - y.at || (x.order || 0) - (y.order || 0));
  let wi = 0, ni = 0;
  const flush = upTo => { let h = ''; while (wi < widgets.length && widgets[wi].at <= upTo) h += widgets[wi++].inline; return h; };
  const flushBlock = start => {
    let h = '';
    while (wi < widgets.length && (widgets[wi].at < start || widgets[wi].at === start && widgets[wi].block)) {
      const w = widgets[wi++];
      h += w.block || `<p class="blk loose">${w.inline}</p>`;
    }
    return h;
  };
  const flushNotes = upTo => { let h = ''; while (ni < notes.length && notes[ni].at <= upTo) h += notes[ni++].html; return h; };
  const cuts = [...new Set([...ins.flat(), ...widgets.map(w => w.at)])].sort((x, y) => x - y);
  const isNew = x => ins.some(([s, e]) => x >= s && x < e);
  const span = (s, e) => e > s ? `<span data-${attr}="${base + s}"${isNew(s) ? ' class="ins"' : ''}>${esc(src.slice(s, e))}</span>` : '';
  const run = (s, e) => {
    let h = flush(s), pos = s;
    for (const c of cuts) {
      if (c <= s) continue;
      if (c >= e) break;
      h += span(pos, c) + flush(c);
      pos = c;
    }
    return h + span(pos, e) + flush(e);
  };
  const inl = ([s, e]) => inlineHTML(src, s, e, run);
  let html = '';
  for (const b of mdBlocks(src)) {
    html += flushBlock(b.s);
    if (b.type === 'h') { const n = Math.min(6, b.level + 1); html += `<h${n} class="blk md-h">${b.segs.map(inl).join('')}</h${n}>`; }
    else if (b.type === 'p') html += `<p class="blk">${inl(b.segs[0])}</p>`;
    else if (b.type === 'li') html += `<div class="blk md-li${b.marker ? '' : ' cont'}" style="--d:${b.depth}"><span class="md-bullet">${/\d/.test(b.marker) ? esc(b.marker) : ''}</span><span class="md-lic">${b.segs.map(inl).join('')}</span></div>`;
    else if (b.type === 'quote') html += `<blockquote class="blk">${b.segs.map(inl).join(' ')}</blockquote>`;
    else if (b.type === 'code') html += `<pre class="blk">${b.segs.map(([s, e]) => run(s, e)).join('')}</pre>`;
    else if (b.type === 'table') html += `<table class="md-table">${b.rows.map(r => `<tr>${r.map(c => `<td class="blk">${inl(c)}</td>`).join('')}</tr>`).join('')}</table>`;
    else html += '<hr>';
    html += flushNotes(b.e);
  }
  return html + flushBlock(Infinity) + flushNotes(Infinity);
}

// ---- What changed since the last round: lines first, then words inside changed lines ----
function lcs(a, b) {
  let p = 0, q = 0;
  while (p < a.length && p < b.length && a[p] === b[p]) p++;
  while (q < a.length - p && q < b.length - p && a[a.length - 1 - q] === b[b.length - 1 - q]) q++;
  const n = a.length - p - q, m = b.length - p - q, ops = [];
  for (let i = 0; i < p; i++) ops.push(['=', i, i]);
  if (n * m > 4e6) {
    for (let i = 0; i < n; i++) ops.push(['-', p + i]);
    for (let j = 0; j < m; j++) ops.push(['+', p + j]);
  } else {
    const W = m + 1, L = new Uint16Array((n + 1) * W);
    for (let i = n - 1; i >= 0; i--) for (let j = m - 1; j >= 0; j--)
      L[i * W + j] = a[p + i] === b[p + j] ? L[(i + 1) * W + j + 1] + 1 : Math.max(L[(i + 1) * W + j], L[i * W + j + 1]);
    let i = 0, j = 0;
    while (i < n && j < m) {
      if (a[p + i] === b[p + j]) { ops.push(['=', p + i, p + j]); i++; j++; }
      else if (L[(i + 1) * W + j] >= L[i * W + j + 1]) ops.push(['-', p + i++]);
      else ops.push(['+', p + j++]);
    }
    while (i < n) ops.push(['-', p + i++]);
    while (j < m) ops.push(['+', p + j++]);
  }
  for (let k = q; k > 0; k--) ops.push(['=', a.length - k, b.length - k]);
  return ops;
}
const tokens = (t, s, e) => [...t.slice(s, e).matchAll(/\s+|[\p{L}\p{N}][\p{L}\p{N}'’_-]*|[^\s\p{L}\p{N}]/gu)].map(m => ({s: s + m.index, e: s + m.index + m[0].length, t: m[0]}));
// Segments in order: {t:'=', p, o, n} kept, {t:'-', p, n, at, block} removed (at: where it was in
// the new text), {t:'+', o, n} added. p is an offset in the old text, o in the new.
const diffs = new Map();
function docDiff(old, now) {
  const key = old.length + ':' + now.length + ':' + old.slice(0, 64) + now.slice(-64);
  const hit = diffs.get(key);
  if (hit && hit.old === old && hit.now === now) return hit.segs;
  const segs = diffText(old, now);
  diffs.clear();
  diffs.set(key, {old, now, segs});
  return segs;
}
function diffText(old, now) {
  const lines = t => { let at = 0; return t.split('\n').map(l => { const r = {s: at, e: at + l.length + 1, t: l}; at = r.e; return r; }); };
  const A = lines(old), B = lines(now), segs = [];
  A[A.length - 1].e--; B[B.length - 1].e--;
  let cursor = 0;
  const keep = (p, o, n) => { const g = segs[segs.length - 1]; if (g?.t === '=' && g.p + g.n === p && g.o + g.n === o) g.n += n; else segs.push({t: '=', p, o, n}); cursor = o + n; };
  const ops = lcs(A.map(l => l.t), B.map(l => l.t));
  for (let i = 0; i < ops.length;) {
    if (ops[i][0] === '=') { const a = A[ops[i][1]], b = B[ops[i][2]]; keep(a.s, b.s, Math.min(a.e - a.s, b.e - b.s)); i++; continue; }
    const dels = [], adds = [];
    for (; i < ops.length && ops[i][0] !== '='; i++) (ops[i][0] === '-' ? dels : adds).push(ops[i][0] === '-' ? A[ops[i][1]] : B[ops[i][1]]);
    const ps = dels[0]?.s, pe = dels[dels.length - 1]?.e, os = adds[0]?.s ?? cursor, oe = adds[adds.length - 1]?.e;
    if (!adds.length) { segs.push({t: '-', p: ps, n: pe - ps, at: cursor, block: true}); continue; }
    if (!dels.length) { segs.push({t: '+', o: os, n: oe - os}); cursor = oe; continue; }
    const ta = tokens(old, ps, pe), tb = tokens(now, os, oe), wops = lcs(ta.map(x => x.t), tb.map(x => x.t));
    // A rewritten sentence reads better whole than as confetti of common words.
    // A pure insertion or deletion inside a line keeps its words; only a real rewrite goes whole.
    const same = wops.filter(o => o[0] === '=').reduce((n, o) => n + ta[o[1]].t.trim().length, 0);
    const size = Math.min(old.slice(ps, pe).replace(/\s/g, '').length, now.slice(os, oe).replace(/\s/g, '').length);
    if (same < size * .5) { segs.push({t: '-', p: ps, n: pe - ps, at: os, block: true}, {t: '+', o: os, n: oe - os}); cursor = oe; continue; }
    // A lone short word or mark kept between two changes ("the", ":") is folded into the change.
    for (let k = 0; k < wops.length; k++) {
      if (wops[k][0] !== '=') continue;
      let z = k;
      while (z + 1 < wops.length && wops[z + 1][0] === '=') z++;
      const kept = wops.slice(k, z + 1).map(o => ta[o[1]].t), words = kept.filter(t => t.trim()).length;
      if (k > 0 && z < wops.length - 1 && words <= 1 && kept.join('').trim().length <= 4) {
        const run = wops.slice(k, z + 1);
        wops.splice(k, z - k + 1, ...run.map(o => ['-', o[1]]), ...run.map(o => ['+', o[2]]));
        z = k + 2 * run.length - 1;
      }
      k = z;
    }
    for (let k = 0; k < wops.length;) {
      if (wops[k][0] === '=') { const a = ta[wops[k][1]], b = tb[wops[k][2]]; keep(a.s, b.s, a.e - a.s); k++; continue; }
      const d = [], add = [];
      for (; k < wops.length && wops[k][0] !== '='; k++) (wops[k][0] === '-' ? d : add).push(wops[k][0] === '-' ? ta[wops[k][1]] : tb[wops[k][1]]);
      const at = add.length ? add[0].s : cursor;
      if (d.length) segs.push({t: '-', p: d[0].s, n: d[d.length - 1].e - d[0].s, at});
      if (add.length) { segs.push({t: '+', o: add[0].s, n: add[add.length - 1].e - add[0].s}); cursor = add[add.length - 1].e; }
    }
  }
  return segs;
}
// Where a stretch of the old text is now: kept parts in the new text, removed parts in the old.
function mapOld(segs, s, e) {
  const out = [];
  for (const g of segs) {
    if (g.t === '+' || g.p >= e || g.p + g.n <= s) continue;
    const a = Math.max(s, g.p), b = Math.min(e, g.p + g.n);
    out.push(g.t === '=' ? {attr: 'o', s: g.o + a - g.p, e: g.o + b - g.p} : {attr: 'p', s: a, e: b});
  }
  return out;
}
function anchorOld(segs, q) {
  let at = 0;
  for (const g of segs) {
    if (g.t === '=' && q >= g.p && q <= g.p + g.n) return g.o + q - g.p;
    if (g.t === '-' && q >= g.p && q <= g.p + g.n) return g.at;
    if (g.t !== '-' && g.p !== undefined && g.p > q) break;
    if (g.t !== '-') at = g.o + g.n;
  }
  return at;
}
// Did the agent act on an old mark? Rewrites count as followed when the new words are in the text.
function followed(m, segs, now) {
  const touched = mapOld(segs, m.start, m.end).some(x => x.attr === 'p');
  if (m.kind === 'rewrite' && m.text && now.replace(/\s+/g, ' ').includes(m.text.replace(/\s+/g, ' ').trim())) return 'as written';
  return touched ? 'changed' : 'unchanged';
}

// ---- Choosing a passage: a tap takes the sentence; widen or narrow from there ----
function sentences(text) {
  if (typeof Intl !== 'undefined' && Intl.Segmenter) return [...new Intl.Segmenter('en', {granularity: 'sentence'}).segment(text)].map(s => [s.index, s.index + s.segment.length]);
  return [...text.matchAll(/[^.!?]*(?:[.!?]+[)"'”’\]]*\s*|$)/g)].filter(m => m[0]).map(m => [m.index, m.index + m[0].length]);
}
function unitAt(text, i, level) {
  let a = 0, b = text.length;
  if (level !== 'paragraph') {
    [a, b] = sentences(text).find(([x, y]) => i >= x && i < y) || [a, b];
    if (level === 'phrase') {
      let pa = a, pb = b;
      for (const m of text.slice(a, b).matchAll(/[,;:()–—]|\s-\s/g)) {
        const k = a + m.index;
        if (k < i) pa = k + m[0].length; else { pb = k; break; }
      }
      [a, b] = [pa, pb];
    }
  }
  while (a < b && /\s/.test(text[a])) a++;
  while (b > a && /\s/.test(text[b - 1])) b--;
  return [a, b];
}
const runsOf = (root, attr = 'o') => [...root.querySelectorAll(`[data-${attr}]`)];
function blockText(block) {
  let text = '';
  const map = [];
  for (const r of runsOf(block)) {
    const o = +r.dataset.o, t = r.textContent;
    for (let i = 0; i < t.length; i++) map.push(o + i);
    text += t;
  }
  return {text: text.replace(/\s/g, ' '), map};
}
function runAt(at) {
  return runsOf($('#sheet-text')).find(r => at >= +r.dataset.o && at < +r.dataset.o + r.textContent.length);
}
function pickPassage(at, level) {
  const run = runAt(at), block = run?.closest('.blk');
  if (!block) return;
  const {text, map} = blockText(block), i = Math.max(0, map.indexOf(at));
  const [a, b] = unitAt(text, i, level);
  if (b <= a) return;
  paper.passage = {s: map[a], e: map[b - 1] + 1, via: 'tap', at, level};
  paper.writing = null;
}
function caretAt(x, y) {
  if (document.caretPositionFromPoint) { const p = document.caretPositionFromPoint(x, y); return p && {node: p.offsetNode, offset: p.offset}; }
  if (document.caretRangeFromPoint) { const r = document.caretRangeFromPoint(x, y); return r && {node: r.startContainer, offset: r.startOffset}; }
  return null;
}
function offsetAtPoint(x, y) {
  const c = caretAt(x, y);
  const run = c?.node?.nodeType === 3 ? c.node.parentElement : null;
  if (!run?.dataset?.o || !$('#sheet-text')?.contains(run)) return null;
  return +run.dataset.o + Math.min(c.offset, run.textContent.length - 1);
}
function selectionPassage() {
  const sel = getSelection(), text = current()?.doc?.text;
  if (!sel?.rangeCount || sel.isCollapsed || !text) return null;
  const range = sel.getRangeAt(0), root = $('#sheet-text');
  if (!root?.contains(range.commonAncestorContainer)) return null;
  const runs = runsOf(root).filter(r => range.intersectsNode(r));
  if (!runs.length) return null;
  const end = r => +r.dataset.o + r.textContent.length;
  let s = +runs[0].dataset.o, e = end(runs[runs.length - 1]);
  if (runs[0].contains(range.startContainer) && range.startContainer.nodeType === 3) s += range.startOffset;
  if (runs[runs.length - 1].contains(range.endContainer) && range.endContainer.nodeType === 3) e = +runs[runs.length - 1].dataset.o + range.endOffset;
  if (runs.length > 1 && s >= end(runs[0])) s = +runs[1].dataset.o;
  if (runs.length > 1 && e <= +runs[runs.length - 1].dataset.o) e = end(runs[runs.length - 2]);
  while (s < e && /\s/.test(text[s])) s++;
  while (e > s && /\s/.test(text[e - 1])) e--;
  return e > s ? {s, e, via: 'select'} : null;
}
function passageText(s, e) {
  let t = '';
  for (const r of runsOf($('#sheet-text'))) {
    const o = +r.dataset.o, x = r.textContent;
    if (o < e && o + x.length > s) t += x.slice(Math.max(0, s - o), Math.min(x.length, e - o));
  }
  return t.replace(/\s+/g, ' ').trim();
}

// ---- The sheet ----
const previousDoc = a => (a.history || []).slice().reverse().find(r => r.doc);
const CARET = '<svg class="caret" viewBox="0 0 12 14" aria-hidden="true"><path d="M1.5 12.5 6.2 2.5 10.8 12.6"/></svg>';
function paperParts(a) {
  const doc = a.doc, prev = previousDoc(a), marks = textMarks();
  const diff = prev && paper.changes ? docDiff(prev.doc.text, doc.text) : null;
  const widgets = [], notes = [], ins = [];
  marks.forEach((m, i) => {
    const n = i + 1;
    if (m.kind === 'rewrite') widgets.push({at: m.end, order: 2, inline: `<ins class="rw" data-mark="${esc(m.id)}" title="Rewrite: tap to change">${CARET}${esc(m.text || '')}</ins>`});
    else if (m.text) {
      widgets.push({at: m.end, order: 3, inline: `<sup class="mref" data-mark="${esc(m.id)}">${n}</sup>`});
      notes.push({at: m.end, html: `<div class="mnote" data-mark="${esc(m.id)}" data-n="${n}"><b>${n}</b> ${esc(m.text)}</div>`});
    }
  });
  let old = [];
  if (diff) {
    for (const g of diff) {
      if (g.t === '+') ins.push([g.o, g.o + g.n]);
      if (g.t === '-') {
        const gone = prev.doc.text.slice(g.p, g.p + g.n);
        widgets.push({at: g.at, order: g.block ? -1 : 0, inline: `<del class="gone"><span data-p="${g.p}">${esc(gone)}</span></del>`,
          block: g.block ? `<div class="gone-block">${docHTML(gone, {attr: 'p', base: g.p})}</div>` : ''});
        if (!gone.trim()) widgets.pop();
      }
    }
    old = textMarks(prev.marks || []);
    old.forEach(m => {
      if (!m.text) return;
      const status = followed(m, diff, doc.text);
      notes.push({at: anchorOld(diff, m.end), order: -1, html: `<div class="mnote old ${status === 'unchanged' ? 'open' : 'done'}" data-old="${esc(m.id)}"><small>Round ${prev.round || 1} ${esc(MARK_NAME[m.kind].toLowerCase())} · ${status}</small>${m.kind === 'rewrite' ? CARET : ''}${esc(m.text)}</div>`});
    });
  }
  return {html: docHTML(doc.text, {ins, widgets, notes}), diff, prev, old};
}
function rubricHTML(a) {
  const prev = previousDoc(a);
  if (!prev) return '';
  const old = textMarks(prev.marks || []), r = prev.round || 1;
  let done = '';
  if (old.length) {
    const diff = docDiff(prev.doc.text, a.doc.text), acted = old.filter(m => followed(m, diff, a.doc.text) !== 'unchanged').length;
    done = ` · ${acted} of your ${old.length} marked passages changed`;
  }
  return `<div class="rubric"><span>Since round ${r}: ${paper.changes ? `<span class="ins">new</span> <del class="gone">removed</del> <span class="old-ink">your round ${r} marks</span>` : 'changes hidden'}${done}</span><button id="changes" class="chip ${paper.changes ? 'on' : ''}" aria-pressed="${paper.changes}">Changes</button></div>`;
}
function gradeHTML(a) {
  if (!a.answer) return '';
  const v = a.answer.verdict, pass = ['accept', 'acknowledge', 'pick'].includes(v);
  const word = v === 'pick' ? answerLine(a) : verdictWord(a, v);
  return `<div class="grade ${pass ? 'pass' : 'again'}"><span class="grade-word">${pass ? '<svg viewBox="0 0 40 34" aria-hidden="true"><path d="M3 18c4 3 7 7 10 12C18 18 26 8 37 3"/></svg>' : ''}${esc(word)}</span>${a.answer.comment ? `<p>${esc(a.answer.comment)}</p>` : ''}<small>${esc((a.answer.by || USER) + givenOn(a.answer))} · ${esc(formatDate(a.answer.at))}</small>${cameHTML(a)}</div>`;
}
function paperShell(a, text) {
  const prev = previousDoc(a);
  return `<section class="paper${a.status !== 'open' && !state.changing ? ' graded' : ''}" id="paper">
    <header class="sheet-head"><span>${esc(a.doc.name)}</span><span>${(a.round || 1) > 1 ? 'Round ' + a.round : ''}</span></header>
    <div id="rubric">${rubricHTML(a)}</div>
    <div class="sheet-body" id="sheet-body"><div class="sheet-text" id="sheet-text"></div><svg class="ink" id="ink" aria-hidden="true"></svg><div class="tray" id="tray" hidden></div></div>
    <footer class="sheet-foot">${gradeHTML(a)}
      <label class="foot-note"><textarea id="reply" rows="1" placeholder="${prev ? 'A word at the bottom of the page' : 'A word at the bottom of the page (optional)'}">${esc(text)}</textarea></label>
      <small id="paper-status"></small></footer>
  </section>`;
}
function renderPaper(force = false) {
  const a = current(), box = $('#sheet-text');
  if (!a?.doc || !box) return;
  const sig = JSON.stringify([a.id, a.round, paper.changes, textMarks()]);
  if (force || sig !== paper.sig) {
    paper.sig = sig;
    box.innerHTML = paperParts(a).html;
  }
  const marks = textMarks().length;
  const status = $('#paper-status');
  if (status) status.textContent = marks ? `${marks} mark${marks > 1 ? 's' : ''} · ${isSaving() ? 'saving…' : state.dirty ? 'not sent yet' : 'saved'}` : 'Tap a sentence to mark it.';
  inkPaper();
  renderTray();
}

// ---- Ink: the grader's hand, drawn over the text ----
function seeded(seed) {
  let h = 2166136261;
  for (const c of String(seed)) h = Math.imul(h ^ c.charCodeAt(0), 16777619);
  return () => { h += 0x6D2B79F5; let t = h; t = Math.imul(t ^ t >>> 15, t | 1); t ^= t + Math.imul(t ^ t >>> 7, t | 61); return ((t ^ t >>> 14) >>> 0) / 4294967296; };
}
const pt = p => p[0].toFixed(1) + ' ' + p[1].toFixed(1);
function smooth(ps) {
  let d = 'M' + pt(ps[0]);
  for (let i = 0; i < ps.length - 1; i++) {
    const p0 = ps[i - 1] || ps[i], p1 = ps[i], p2 = ps[i + 1], p3 = ps[i + 2] || p2;
    d += ` C${pt([p1[0] + (p2[0] - p0[0]) / 6, p1[1] + (p2[1] - p0[1]) / 6])} ${pt([p2[0] - (p3[0] - p1[0]) / 6, p2[1] - (p3[1] - p1[1]) / 6])} ${pt(p2)}`;
  }
  return d;
}
function handLine(r, y, rnd) {
  const n = Math.max(2, Math.round(r.w / 70)), tilt = (rnd() - .5) * Math.min(4, r.w / 30), ps = [];
  for (let k = 0; k <= n; k++) ps.push([r.x - 3 + (r.w + 6) * k / n, y + tilt * (k / n - .5) + (rnd() - .5) * 1.5]);
  return smooth(ps);
}
function handLoop(r, rnd) {
  const cx = r.x + r.w / 2, cy = r.y + r.h / 2, rx = r.w / 2 + 8, ry = r.h / 2 + 5, a0 = -Math.PI * (.6 + rnd() * .15), ps = [];
  for (let k = 0; k <= 30; k++) {
    const t = a0 + Math.PI * 2 * (1.1 + rnd() * .01) * k / 30, grow = 1 + .1 * k / 30, wob = 1 + (rnd() - .5) * .05;
    ps.push([cx + Math.cos(t) * rx * wob * grow, cy + Math.sin(t) * ry * wob * grow]);
  }
  return smooth(ps);
}
function handTick(x, y, h) {
  const s = h / 20;
  return smooth([[x, y], [x + 3 * s, y + 4 * s], [x + 6 * s, y + 8 * s], [x + 11 * s, y - 1 * s], [x + 19 * s, y - 11 * s]]);
}
function lineRects(attr, s, e) {
  const body = $('#sheet-body'), box = body.getBoundingClientRect(), out = [];
  for (const el of runsOf($('#sheet-text'), attr)) {
    const o = +el.dataset[attr], t = el.firstChild;
    if (!t || o >= e || o + t.length <= s) continue;
    const r = document.createRange();
    r.setStart(t, Math.max(0, s - o));
    r.setEnd(t, Math.min(t.length, e - o));
    for (const c of r.getClientRects()) if (c.width > .5) out.push({x: c.left - box.left, y: c.top - box.top, w: c.width, h: c.height});
  }
  out.sort((p, q) => p.y - q.y || p.x - q.x);
  const lines = [];
  for (const r of out) {
    const l = lines.find(l => Math.abs(l.y + l.h / 2 - r.y - r.h / 2) < Math.min(l.h, r.h) / 2);
    if (!l) { lines.push({...r}); continue; }
    const x0 = Math.min(l.x, r.x), x1 = Math.max(l.x + l.w, r.x + r.w), y0 = Math.min(l.y, r.y), y1 = Math.max(l.y + l.h, r.y + r.h);
    Object.assign(l, {x: x0, y: y0, w: x1 - x0, h: y1 - y0});
  }
  return lines;
}
function markInk(m, pieces, cls) {
  const lines = pieces.flatMap(p => lineRects(p.attr, p.s, p.e)).sort((p, q) => p.y - q.y || p.x - q.x);
  if (!lines.length) return {svg: '', lines};
  const rnd = seeded(m.id), path = d => `<path class="${cls}" d="${d}"/>`;
  let svg = '';
  if (m.kind === 'strike' || m.kind === 'rewrite') for (const r of lines) { svg += path(handLine(r, r.y + r.h * (.55 + (rnd() - .5) * .08), rnd)); }
  if (m.kind === 'note') {
    if (lines.length === 1) svg += path(handLoop(lines[0], rnd));
    else for (const r of lines) svg += path(handLine(r, r.y + r.h + 1.5, rnd));
  }
  if (m.kind === 'tick') { const l = lines[lines.length - 1]; svg += `<path class="${cls} tick" d="${handTick(l.x + l.w + 3, l.y + l.h * .55, l.h)}"/>`; }
  return {svg, lines};
}
function inkPaper() {
  const a = current(), body = $('#sheet-body'), svg = $('#ink'), sheet = $('#paper');
  if (!a?.doc || !body || !svg) return;
  sheet.classList.toggle('wide', sheet.clientWidth >= 820);
  const wide = sheet.classList.contains('wide'), W = body.clientWidth;
  const marks = textMarks(), prev = previousDoc(a);
  const diff = prev && paper.changes ? docDiff(prev.doc.text, a.doc.text) : null;
  let out = '';
  const p = paper.passage;
  if (p) for (const r of lineRects('o', p.s, p.e)) out += `<rect class="hl" x="${(r.x - 2).toFixed(1)}" y="${(r.y - 1).toFixed(1)}" width="${(r.w + 4).toFixed(1)}" height="${(r.h + 2).toFixed(1)}" rx="3"/>`;
  const first = {};
  if (diff) for (const m of textMarks(prev.marks || [])) {
    const ink = markInk(m, mapOld(diff, m.start, m.end), 'old');
    out += ink.svg;
    first['old:' + m.id] = ink.lines[0];
  }
  for (const m of marks) {
    const ink = markInk(m, [{attr: 'o', s: m.start, e: m.end}], 'red');
    out += ink.svg;
    first[m.id] = ink.lines[0];
  }
  // In the margin on a wide sheet, each note level with its passage, pushed down past the one above.
  let floor = 0, bottom = 0;
  for (const n of $$('#sheet-text .mnote')) {
    n.style.top = '';
    if (!wide) continue;
    const line = first[n.dataset.mark || 'old:' + n.dataset.old];
    const top = Math.max(line ? line.y - 4 : floor, floor);
    n.style.top = top + 'px';
    floor = top + n.offsetHeight + 10;
    bottom = Math.max(bottom, floor);
    if (line) out += `<path class="${n.classList.contains('old') ? 'old' : 'red'} lead" d="${smooth([[W + 6, line.y + line.h / 2], [W + 14, (line.y + line.h / 2 + top + 14) / 2], [W + 22, top + 14]])}"/>`;
  }
  body.style.minHeight = wide && bottom ? bottom + 'px' : '';
  svg.setAttribute('width', W);
  svg.setAttribute('height', body.scrollHeight);
  svg.innerHTML = out;
}

// ---- The tray: the grader's pens for the chosen passage ----
const TOOL_ICON = {
  tick: '<path d="M3 11c2 1.5 3.5 3.5 5 6C11 10 15 5 21 2"/>',
  strike: '<text x="12" y="16" text-anchor="middle">abc</text><path d="M1 11.5c7-1 14 .5 22-1"/>',
  rewrite: '<path d="M4 20 12 5l8 15"/>',
  note: '<ellipse cx="12" cy="11.5" rx="10.5" ry="7.5" transform="rotate(-6 12 11.5)"/>',
};
const icon = k => `<svg viewBox="0 0 24 22" aria-hidden="true">${TOOL_ICON[k]}</svg>`;
function renderTray() {
  const tray = $('#tray');
  if (!tray) return;
  const p = paper.passage, w = paper.writing;
  document.body.classList.toggle('writing', !!w);
  if (!p && !w) { tray.hidden = true; tray.innerHTML = ''; delete tray.dataset.key; return; }
  // Rebuild only when the target changes, so a save landing mid-sentence never disturbs the pen.
  const here = p ? marksHere(p) : [];
  const key = JSON.stringify(w ? ['w', w.kind, w.id, w.s, w.e] : ['p', p.s, p.e, p.via, p.level, here.map(m => [m.id, m.kind, m.text])]);
  if (!tray.hidden && tray.dataset.key === key) return placeTray();
  tray.dataset.key = key;
  if (w) {
    const m = w.id && state.marks.find(x => x.id === w.id);
    const hint = {rewrite: 'Write it as it should read', note: 'What is wrong here?', strike: 'Why cut it? (optional)', tick: 'What is right about it? (optional)'}[w.kind];
    tray.innerHTML = `<div class="tray-quote">${icon(w.kind)}<span>${esc(clip(passageText(w.s, w.e), 90))}</span></div>
      <textarea id="pen" rows="2" placeholder="${esc(hint)}" enterkeyhint="done">${esc(w.text || '')}</textarea>
      <div class="tray-row">${m ? '<button id="pen-rub" class="chip rub">✕ Remove mark</button>' : ''}<span class="grow"></span><button id="pen-cancel" class="chip">Cancel</button><button id="pen-ok" class="chip ink-btn">${m ? 'Save' : 'Write it in'}</button></div>`;
    const pen = $('#pen');
    pen.oninput = () => { w.text = pen.value; growPen(pen); };
    pen.onkeydown = e => { if (e.key === 'Enter' && !e.shiftKey) { e.preventDefault(); savePen(); } if (e.key === 'Escape') { e.preventDefault(); closeTray(); } };
    $('#pen-ok').onclick = savePen;
    $('#pen-cancel').onclick = closeTray;
    if ($('#pen-rub')) $('#pen-rub').onclick = () => removeMarks([w.id]);
    growPen(pen);
    placeTray('now');
    pen.focus({preventScroll: true});
    if (w.kind === 'rewrite' && !m) pen.select();
    return;
  }
  const level = l => `<button class="chip ${p.level === l ? 'on' : ''}" data-level="${l}">${l[0].toUpperCase() + l.slice(1)}</button>`;
  const desk = matchMedia('(hover: hover)').matches;
  // What is already marked here comes first, each with its own Remove; the pen it was made with
  // shows pressed, and another pen replaces it.
  const own = here.filter(m => m.start === p.s && m.end === p.e).map(m => m.kind);
  tray.innerHTML = `${here.map(m => `<div class="tray-row here"><button class="chip had" data-edit="${esc(m.id)}" title="${m.kind === 'tick' || m.kind === 'strike' ? 'Add a word' : 'Change it'}">${icon(m.kind)}<span>${esc(MARK_NAME[m.kind])}${m.text ? ': ' + esc(clip(m.text, 28)) : ''}</span></button><button class="chip rub" data-rub="${esc(m.id)}">✕ Remove mark${desk && here.length === 1 ? ' <kbd>Del</kbd>' : ''}</button></div>`).join('')}
    ${p.via === 'tap' ? `<div class="tray-row levels">${level('phrase')}${level('sentence')}${level('paragraph')}</div>` : ''}
    <div class="tray-row tools">${TEXT_MARKS.map(k => `<button class="tool${own.includes(k) ? ' on' : ''}" data-tool="${k}" aria-pressed="${own.includes(k)}">${icon(k)}<span>${MARK_NAME[k]}</span>${desk ? `<kbd>${{tick: 't', strike: 'x', rewrite: 'r', note: 'n'}[k]}</kbd>` : ''}</button>`).join('')}<button class="tool close" id="tray-x" aria-label="Put the pen down">✕</button></div>`;
  $$('[data-level]', tray).forEach(b => b.onclick = () => { pickPassage(p.at, b.dataset.level); paper.passage.level = b.dataset.level; inkPaper(); renderTray(); });
  $$('[data-tool]', tray).forEach(b => b.onclick = () => useTool(b.dataset.tool));
  $$('[data-edit]', tray).forEach(b => b.onclick = () => editMark(b.dataset.edit));
  $$('[data-rub]', tray).forEach(b => b.onclick = () => removeMarks([b.dataset.rub]));
  $('#tray-x').onclick = closeTray;
  placeTray(true);
}
// The marks a passage's tray offers to change or remove: under the tap when the tap landed on a
// mark, otherwise every mark the passage touches.
const marksHere = p => textMarks().filter(m => p.onMark ? m.start <= p.at && m.end > p.at : m.start < p.e && m.end > p.s);
function growPen(t) { t.style.height = 'auto'; t.style.height = Math.min(t.scrollHeight + 2, 200) + 'px'; }
function placeTray(reveal = false) {
  const tray = $('#tray'), body = $('#sheet-body'), target = paper.writing || paper.passage;
  if (!tray || !target) return;
  tray.hidden = false;
  const lines = lineRects('o', target.s, target.e);
  if (!lines.length) return;
  const last = lines[lines.length - 1], W = body.clientWidth, phone = matchMedia('(max-width: 899px)').matches;
  const v = window.visualViewport, zoom = phone && v && v.scale > 1.02 ? v.scale : 1;
  tray.style.top = (last.y + last.h + 10) + 'px';
  if (zoom > 1) {
    // Pinch-zoomed: the tray keeps its normal size on screen and spans what is visible, so the
    // pens and the pen's buttons are in reach without zooming out.
    Object.assign(tray.style, {width: (v.width * zoom - 16) + 'px', transform: `scale(${1 / zoom})`, transformOrigin: '0 0', right: 'auto',
      left: (v.offsetLeft + 8 / zoom - body.getBoundingClientRect().left) + 'px'});
  } else {
    Object.assign(tray.style, {width: '', transform: '', transformOrigin: '', right: '', left: phone ? '' : Math.max(0, Math.min(lines[0].x - 10, W - tray.offsetWidth)) + 'px'});
  }
  if (!reveal) return;
  // On a phone the page itself scrolls: bring the tray into what is on screen (scroll-margin keeps
  // it clear of the bar and the dock); scrollIntoView also pans a pinch-zoomed view to it.
  if (phone) {
    if (!inView(tray)) tray.scrollIntoView({block: 'nearest', behavior: reveal === 'now' ? 'auto' : 'smooth'});
  } else {
    const scroller = $('#detail'), tr = tray.getBoundingClientRect(), view = scroller.getBoundingClientRect(), dock = $('#dock')?.getBoundingClientRect().height || 0;
    if (tr.bottom > view.bottom - dock - 8) scroller.scrollBy({top: tr.bottom - view.bottom + dock + 16, behavior: 'smooth'});
  }
}
// Is the element wholly on screen? The visual viewport is what is visible after pinch zoom and
// with the on-screen keyboard open; element rects and its offsets share layout-viewport coordinates.
function inView(el, margin = 8) {
  const r = el.getBoundingClientRect(), v = window.visualViewport;
  const top = v ? v.offsetTop : 0, left = v ? v.offsetLeft : 0, h = v ? v.height : innerHeight, w = v ? v.width : innerWidth;
  return r.top >= top + margin && r.bottom <= top + h - margin && r.left >= left - 1 && r.right <= left + w + 1;
}
// Pinch zoom, panning and the keyboard change what is visible: the tray follows the view and the
// pen stays in reach.
function followViewport(resized) {
  if (!paper.passage && !paper.writing) return;
  cancelAnimationFrame(paper.viewFrame);
  paper.viewFrame = requestAnimationFrame(() => placeTray());
  if (!resized) return;
  clearTimeout(paper.penTimer);
  paper.penTimer = setTimeout(() => {
    const pen = $('#pen');
    if (paper.writing && pen && document.activeElement === pen && !inView(pen)) pen.scrollIntoView({block: 'nearest'});
  }, 150);
}
function useTool(kind) {
  const p = paper.passage;
  if (!p) return;
  getSelection()?.removeAllRanges();
  // The pen already used here: a tick or a cut comes off again; a rewrite or note opens to change.
  const same = textMarks().find(m => m.kind === kind && m.start === p.s && m.end === p.e);
  if (same) return kind === 'tick' || kind === 'strike' ? removeMarks([same.id]) : editMark(same.id);
  if (kind === 'tick' || kind === 'strike') {
    state.marks = placeMark(state.marks, {id: newMarkId(), kind, start: p.s, end: p.e, text: ''});
    paper.passage = null;
    changed();
    return;
  }
  paper.writing = {kind, s: p.s, e: p.e, text: kind === 'rewrite' ? passageText(p.s, p.e) : ''};
  renderTray();
}
function editMark(id) {
  const m = state.marks.find(x => x.id === id);
  if (!m) return;
  getSelection()?.removeAllRanges();
  paper.passage = {s: m.start, e: m.end, via: 'mark'};
  paper.writing = {kind: m.kind, id: m.id, s: m.start, e: m.end, text: m.text || ''};
  inkPaper();
  renderTray();
}
function savePen() {
  const w = paper.writing;
  if (!w) return;
  const text = ($('#pen')?.value || '').trim();
  let kind = w.kind;
  // A rewrite left empty, or unchanged, is a cut.
  if (kind === 'rewrite' && (!text || text === passageText(w.s, w.e))) kind = 'strike';
  const body = kind === 'rewrite' ? text : kind === 'strike' && w.kind === 'rewrite' ? '' : text;
  const existing = w.id && state.marks.find(x => x.id === w.id);
  if (existing) Object.assign(existing, {kind, text: body});
  else state.marks = placeMark(state.marks, {id: newMarkId(), kind, start: w.s, end: w.e, text: body});
  closeTray();
  changed();
}
function removeMarks(ids) {
  if (!ids.length) return;
  state.marks = state.marks.filter(m => !ids.includes(m.id));
  closeTray();
  changed();
}
function closeTray() {
  paper.passage = null;
  paper.writing = null;
  getSelection()?.removeAllRanges();
  renderTray();
  inkPaper();
}
const newMarkId = () => (crypto.randomUUID?.() || 'mark-' + Date.now() + '-' + Math.random().toString(36).slice(2)).replace(/[^A-Za-z0-9_-]/g, '');
function mountPaper() {
  const text = $('#sheet-text');
  if (!text) return;
  paper.sig = '';
  renderPaper(true);
  text.addEventListener('pointerdown', e => { paper.mouse = e.pointerType === 'mouse'; paper.ignoreClick = false; });
  text.addEventListener('click', e => {
    if (paper.ignoreClick) { paper.ignoreClick = false; return; }
    const marked = e.target.closest('[data-mark]');
    if (marked) return editMark(marked.dataset.mark);
    if (selectionPassage()) return;
    const at = offsetAtPoint(e.clientX, e.clientY);
    const p = paper.passage;
    if (at === null || p && !paper.writing && p.via === 'tap' && at >= p.s && at < p.e) return closeTray();
    const m = markAt(state.marks, at);
    if (m) { paper.passage = {s: m.start, e: m.end, via: 'tap', at, level: null, onMark: true}; paper.writing = null; }
    else pickPassage(at, p?.via === 'tap' && p.level || 'sentence');
    inkPaper();
    renderTray();
  });
  $('#changes')?.addEventListener('click', toggleChanges);
  paper.observer?.disconnect();
  if (typeof ResizeObserver !== 'undefined') {
    let frame;
    paper.observer = new ResizeObserver(() => { cancelAnimationFrame(frame); frame = requestAnimationFrame(() => { inkPaper(); if (paper.passage || paper.writing) placeTray(); }); });
    paper.observer.observe($('#paper'));
    paper.observer.observe(text);
  }
  document.fonts?.ready.then(inkPaper);
}
function toggleChanges() {
  paper.changes = !paper.changes;
  $('#rubric').innerHTML = rubricHTML(current());
  $('#changes').addEventListener('click', toggleChanges);
  renderPaper(true);
}
// A mouse selection becomes the passage when the button comes up.
function paperMouseUp() {
  if (!paper.mouse || !$('#sheet-text')) return;
  paper.mouse = false;
  const p = selectionPassage();
  if (!p) return;
  paper.ignoreClick = true;
  paper.passage = p;
  paper.writing = null;
  getSelection().removeAllRanges();
  inkPaper();
  renderTray();
}
// A long press on a phone selects exactly; the pens then act on that selection.
let selectionTimer;
function paperSelection() {
  if (paper.mouse || !$('#sheet-text')) return;
  clearTimeout(selectionTimer);
  selectionTimer = setTimeout(() => {
    const p = selectionPassage();
    if (!p || paper.writing) return;
    paper.passage = p;
    inkPaper();
    renderTray();
  }, 250);
}

// ---- Keys ----
function pressed(e) {
  if (e.key === 'Escape') { if (viewer) closeViewer(); else if (paper.passage || paper.writing) closeTray(); return; }
  const isTyping = /INPUT|TEXTAREA|SELECT/.test(e.target.tagName);
  // One press answers one ask: a key held down does nothing more, also on a button.
  const isHeld = e.repeat && (e.key === 'Enter' || /^[1-9]$/.test(e.key));
  if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey) {
    // Never the browser's own, which saves the page as a file.
    if (e.key.toLowerCase() === 's') { e.preventDefault(); if (!viewer && !e.repeat) store(); return; }
    // The way to answer that says what was written; a notice is closed.
    if (e.key === 'Enter' && !viewer && current() && !e.target.closest?.('#discuss')) { e.preventDefault(); if (!isHeld) ($('#just') || $('#go'))?.click(); return; }
    if (e.key.toLowerCase() === 'z' && undoable && !isTyping) { e.preventDefault(); undo(); return; }
  }
  if (isTyping) return;
  if (isHeld) { e.preventDefault(); return; }
  if (e.ctrlKey || e.metaKey || e.altKey) return;
  if (paper.passage && !paper.writing && !viewer) {
    const tool = {t: 'tick', x: 'strike', r: 'rewrite', n: 'note'}[e.key.toLowerCase()];
    if (tool) { e.preventDefault(); useTool(tool); return; }
    if (e.key === 'Delete' || e.key === 'Backspace') {
      const here = marksHere(paper.passage);
      if (here.length === 1) { e.preventDefault(); removeMarks([here[0].id]); }
      return;
    }
  }
  if (viewer) {
    if (e.key === 'ArrowRight') moveViewer(1);
    if (e.key === 'ArrowLeft') moveViewer(-1);
    return;
  }
  const key = e.key.toLowerCase();
  if (key === 'j' || key === 'arrowdown' && e.shiftKey) step(1);
  if (key === 'k') step(-1);
  if (!current()) return;
  if (/^[1-9]$/.test(key)) { const o = current().options?.[Number(key) - 1]; if (o) choose(o.name); }
  if (key === 'enter') $('#go')?.click();
  if (key === 'n') { e.preventDefault(); $('#reply').focus(); }
}

// ---- Startup ----
function tab(view) {
  state.archive = view === 'archive';
  state.work = view === 'work';
  ['open', 'archive', 'work'].forEach(v => $('#' + v + '-tab').classList.toggle('on', v === view));
  renderInbox();
}
$('#open-tab').onclick = () => tab('open');
$('#archive-tab').onclick = () => tab('archive');
$('#work-tab').onclick = () => tab('work');
document.addEventListener('keydown', pressed);
$('#undo button').onclick = undo;
window.addEventListener('popstate', () => { if (viewer) closeViewer(true); });
document.addEventListener('selectionchange', paperSelection);
window.visualViewport?.addEventListener('resize', () => followViewport(true));
window.visualViewport?.addEventListener('scroll', () => followViewport(false));
document.addEventListener('mouseup', paperMouseUp);
window.addEventListener('beforeunload', e => {
  if (state.id) saveDraft();
  // What waited out its undo goes now, and has until the question is answered.
  letGo();
  if (isUnsafe()) { e.preventDefault(); e.returnValue = ''; }
});
window.addEventListener('resize', () => { if (viewer) fitViewer(); renderMarks(); });
window.addEventListener('hashchange', () => {
  const id = location.hash.slice(1);
  if (id && id !== state.id && state.asks.some(a => a.id === id)) openAsk(id);
});

// Follows the desk: each change is here at once, and after a break everything is read again.
// A page nobody looks at asks nothing.
const pause = ms => new Promise(done => setTimeout(done, ms));
const looked = () => new Promise(done => document.hidden ? document.addEventListener('visibilitychange', done, {once: true}) : done());
function connected(is) {
  $('#connection').className = is ? 'dot live' : 'dot';
  $('#connection').title = is ? 'Live' : 'Reconnecting';
}
async function follow() {
  let after, stored = -1, seen = 0, isFirst = true;
  for (;;) {
    while (document.hidden) { await looked(); after = undefined; }
    const asking = new AbortController(), late = setTimeout(() => asking.abort(), 40000);
    const left = () => { if (document.hidden) asking.abort(); };
    document.addEventListener('visibilitychange', left);
    try {
      const now = await call('desk_wait', after === undefined ? {stored} : {after, stored}, asking.signal);
      if (outdated(now.page)) return;
      // Fewer changes than before: the desk was put back from a copy, and what is shown is no longer so.
      if (now.change < seen) { location.reload(); return; }
      seen = now.change;
      // Whether a stored answer can still be sent follows its ask.
      if (isFirst || now.change !== after || now.stored !== stored) await readStored();
      stored = now.stored;
      if (isFirst || now.change !== after) await refresh(isFirst);
      else settle();
      await readUntold();
      after = now.change;
      isFirst = false;
      connected(true);
    } catch (e) {
      after = undefined;
      if (!document.hidden) {
        connected(false);
        if (isFirst) notify(e.message, true);
        await pause(1500);
      }
    } finally {
      clearTimeout(late);
      document.removeEventListener('visibilitychange', left);
    }
  }
}
follow();
