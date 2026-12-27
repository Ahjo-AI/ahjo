renderDetail = () => {}; renderMarks = () => {}; renderInbox = () => {};
const said = []; notify = text => said.push(text);
const pin = (id, text = '') => ({id, kind: 'pin', media: 'm1', points: [[0, 0]], text});
const ask = (id, revision, marks = [], round = 1) => ({id, round, revision, kind: 'look', title: 'T', status: 'open', media: [], options: [], marks, comments: [], history: []});
const texts = marks => marks.map(m => m.id + m.text);
const draft = id => JSON.parse(kept.get(draftKey(id, 1)));

// The desk as it is, and calls that wait until they are let on.
const desk = {L1: ask('L1', 1, [pin('a'), pin('b')]), L2: ask('L2', 1)};
const log = [], held = [];
let isHeld = false, isRefused = false;
call = async (command, asked) => {
  log.push(command);
  if (isHeld && command === 'ask_mark') await new Promise((on, off) => held.push({on, off}));
  if (command === 'ask_list') return {asks: [], change: 0};
  const now = desk[asked.id];
  if (command === 'ask_show') return structuredClone(now);
  if (asked.marks && asked.revision !== now.revision) throw Object.assign(Error('changed'), {code: 'ask_changed'});
  if (command === 'ask_answer' && isRefused) throw Error('refused');
  return structuredClone(desk[asked.id] = {...now, revision: now.revision + 1, marks: structuredClone(asked.marks || now.marks), isAnswered: command === 'ask_answer'});
};
const mark = marks => { state.marks = marks; state.dirty = true; saveDraft(); };
await openAsk('L1');

// What was marked elsewhere meanwhile stays beside what was marked, changed and removed here.
desk.L1 = ask('L1', 5, [pin('a', ' there'), pin('b'), pin('c')]);
mark([pin('a'), pin('d')]);
await persistMarks();
assert.same(texts(desk.L1.marks), ['a there', 'c', 'd']);
assert.same(texts(state.marks), ['a there', 'c', 'd']);
assert.equal(state.dirty, false);

// The answer takes its marks with it in one request, beside those made elsewhere meanwhile. Refused, neither is on the ask, and the marks are still here to send.
desk.L1 = ask('L1', desk.L1.revision + 1, [...desk.L1.marks, pin('x')]);
mark([...state.marks, pin('e')]);
nodes['#reply'] = {...node(), value: ''};
log.length = 0;
const had = desk.L1;
isRefused = true;
await answer('accept');
assert.same([desk.L1 === had, state.dirty, texts(state.marks).includes('e')], [true, true, true]);
isRefused = false;
await answer('accept');
assert.equal(log.includes('ask_mark'), false);
assert.same(texts(desk.L1.marks), ['a there', 'c', 'd', 'x', 'e']);
assert.equal(desk.L1.isAnswered, true);

// Saved or not once another ask is open, it is the first one's draft that says so.
for (const isSaved of [true, false]) {
  desk.L1 = ask('L1', desk.L1.revision + 1);
  kept.clear();
  await openAsk('L1');
  isHeld = true;
  mark([pin('g')]);
  const late = persistMarks();
  late.catch(() => {});
  await turns();
  await openAsk('L2');
  mark([pin('z')]);
  state.dirty = false;
  isHeld = false;
  isSaved ? held.shift().on() : held.shift().off(Error('away'));
  await late.catch(e => assert.ok(!isSaved, e.message));
  assert.equal(draft('L1').dirty, !isSaved);
  assert.same(texts(draft('L1').marks), ['g']);
  assert.equal(state.dirty, false);
  assert.same(texts(state.marks), ['z']);
}

// One made while others were being saved is still to be saved when its ask is opened again.
desk.L1 = ask('L1', desk.L1.revision + 1);
kept.clear();
await openAsk('L1');
isHeld = true;
mark([pin('g')]);
const part = persistMarks();
await turns();
mark([pin('g'), pin('h')]);
showAsk(askOf(desk.L2), false);
isHeld = false;
held.shift().on();
await part;
assert.same([draft('L1').dirty, texts(draft('L1').marks)], [true, ['g', 'h']]);

// Marks not sent stay with their ask's draft while another is open, and off the desk, where its agent would see them.
kept.clear();
showAsk(askOf(desk.L1), false);
log.length = 0;
mark([pin('g'), pin('i')]);
await openAsk('L2');
await openAsk('L1');
assert.same(texts(state.marks), ['g', 'i']);
assert.equal(log.includes('ask_mark'), false);

// A new round that comes meanwhile is given neither the marks of the one before nor what became of them, and stays open.
for (const isSaved of [true, false]) {
  kept.clear();
  desk.L1 = ask('L1', desk.L1.revision + 1);
  showAsk(askOf(desk.L1), false);
  isHeld = true;
  mark([pin('h')]);
  const old = persistMarks();
  old.catch(() => {});
  await turns();
  take(askOf(ask('L1', 900, [pin('n')], 2)));
  isHeld = false;
  isSaved ? held.shift().on() : held.shift().off(Error('away'));
  await old.catch(() => {});
  assert.same([state.round, state.dirty, state.base, texts(state.marks)], [2, false, JSON.stringify([pin('n')]), ['n']]);
}
desk.L1 = ask('L1', 901);
showAsk(askOf(desk.L1), false);
const real = call;
let letAnswer;
call = (command, asked) => command === 'ask_answer' ? new Promise(done => letAnswer = done) : real(command, asked);
const lateAnswer = answer('accept');
await turns();
take(askOf(ask('L1', 902, [], 2)));
letAnswer({});
await lateAnswer;
assert.same([state.id, state.round], ['L1', 2]);
