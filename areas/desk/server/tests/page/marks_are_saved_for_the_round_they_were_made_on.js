renderDetail = () => {}; renderMarks = () => {}; renderInbox = () => {};
const said = []; notify = text => said.push(text);
const pin = (id, text = '') => ({id, kind: 'pin', media: 'm1', points: [[0, 0]], text});
const ask = (id, revision, marks = [], round = 1) => ({id, round, revision, kind: 'look', title: 'T', status: 'open', media: [], options: [], marks, comments: [], history: []});
const texts = marks => marks.map(m => m.id + m.text);
const draft = id => JSON.parse(kept.get(draftKey(id, 1)));

// The desk as it is, and calls that wait until they are let on.
const desk = {L1: ask('L1', 1, [pin('a'), pin('b')]), L2: ask('L2', 1)};
const log = [], held = [];
let isHeld = false;
call = async (command, asked) => {
  log.push(command);
  if (isHeld && command === 'ask_mark') await new Promise((on, off) => held.push({on, off}));
  if (command === 'ask_list') return {asks: [], change: 0};
  if (command === 'ask_answer') return {};
  const now = desk[asked.id];
  if (command === 'ask_show') return structuredClone(now);
  if (asked.revision !== now.revision) throw Object.assign(Error('changed'), {code: 'ask_changed'});
  return structuredClone(desk[asked.id] = {...now, revision: now.revision + 1, marks: structuredClone(asked.marks)});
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

// A mark made while others are being saved is saved before the answer goes.
isHeld = true;
mark([...state.marks, pin('e')]);
nodes['#reply'] = {...node(), value: ''};
log.length = 0;
const answering = answer('accept');
await turns();
mark([...state.marks, pin('f')]);
isHeld = false;
held.shift().on();
await answering;
assert.same(log.filter(c => c !== 'ask_list'), ['ask_mark', 'ask_mark', 'ask_answer']);
assert.same(texts(desk.L1.marks).slice(-2), ['e', 'f']);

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

// Of two asks opened, the later stays, also when the first waited for marks.
kept.clear();
desk.L3 = ask('L3', 1);
showAsk(askOf(desk.L1), false);
isHeld = true;
mark([pin('g'), pin('i')]);
const firstOpened = openAsk('L2');
await turns();
await openAsk('L3');
isHeld = false;
held.shift().on();
await firstOpened;
assert.equal(state.id, 'L3');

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
