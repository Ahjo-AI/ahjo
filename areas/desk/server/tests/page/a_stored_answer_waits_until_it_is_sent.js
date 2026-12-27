renderMarks = () => {}; renderInbox = () => {};
renderDetail = (a, text = '') => { nodes['#reply'] = {...node(), value: text}; };
const said = []; notify = text => said.push(text);
const pin = id => ({id, kind: 'pin', media: 'm1', points: [[0, 0]], text: 'here'});
const ask = (id, round = 1, more) => ({id, round, revision: round, kind: 'decide', title: 'T', status: 'open', media: [], options: [{name: 'Oak'}, {name: 'Ash'}], marks: [], comments: [], history: [], session: 'lamp-maker', ...more});
const asks = {L1: ask('L1'), L2: ask('L2')};
let stored = [], change = 0;
const log = [];
call = async (command, asked) => {
  log.push([command, asked]);
  if (command === 'ask_list') return {asks: Object.values(asks), change: 1};
  if (command === 'ask_show') return structuredClone(asks[asked.id]);
  if (command === 'stored_list') return {stored: structuredClone(stored), change};
  const was = stored.find(it => it.id === asked.id);
  if (['stored_save', 'ask_answer'].includes(command) && was && was.change !== asked.stored) throw Object.assign(Error('stored elsewhere since'), {code: 'stored_changed'});
  if (command === 'ask_answer') { stored = stored.filter(it => it !== was); change++; }
  if (command === 'stored_save') {
    const it = {desk: 'lamps', id: asked.id, round: asked.round, change: ++change, marks: asked.marks, answer: {verdict: asked.verdict, options: asked.options, comment: asked.comment, answers: asked.answers, attachments: []}};
    stored = [...stored.filter(was => was.id !== it.id), it];
    return structuredClone(it);
  }
  if (command === 'stored_send') { stored = stored.filter(it => !asked.asks.some(sent => sent.id === it.id && it.id !== 'L2')); return {sent: [{desk: 'lamps', ask: asks.L1}], refused: [{desk: 'lamps', id: 'L2', why: 'the ask has a new round'}]}; }
  return {};
};
const did = command => log.filter(([name]) => name === command).map(([, asked]) => asked);
await refresh();
await openAsk('L1');

// Stored whole, the marks with it: nothing goes onto the ask, and the next one opens.
state.selected = 'Ash';
state.marks = [pin('a')];
state.dirty = true;
nodes['#reply'].value = 'It bends';
saveDraft();
await store();
assert.same(did('stored_save').map(it => [it.verdict, it.options, it.comment, it.marks.length]), [['pick', ['Ash'], 'It bends', 1]]);
assert.same([did('ask_answer').length, did('ask_mark').length], [0, 0]);
assert.equal(state.id, 'L2');
assert.same(visible().map(a => a.id), ['L2']);
assert.same(storedAsks().map(a => a.id), ['L1']);

// It opens as it was stored, and leaves no draft of its own.
await openAsk('L1');
assert.same([state.selected, nodes['#reply'].value, state.marks.length], ['Ash', 'It bends', 1]);
saveDraft();
assert.equal(kept.size, 0);

// Stored anew on another device, it is shown so here, but never over what is being written.
const elsewhere = comment => { stored = [{...stored[0], change: ++change, answer: {...stored[0].answer, comment}}]; };
elsewhere('It bends well');
await readStored();
assert.equal(nodes['#reply'].value, 'It bends well');
nodes['#reply'].value = 'It bends well, and is light';
elsewhere('Something else');
await readStored();
assert.equal(nodes['#reply'].value, 'It bends well, and is light');
// Nor does what was stored before go in its place.
state.ticked = new Set(['L1']);
await sendTicked();
assert.equal(did('stored_send').length, 0);
// It is shown beside it, and either can be chosen. Read here before the press, it is no more overwritten than one that was not, however often it is pressed.
assert.match(storedHTML(state.ask), /Stored elsewhere.*use-stored.*keep-mine.*Something else/);
const both = async () => { for (const press of [store, store, () => answer('marks'), () => answer('marks')]) { await press(); await turns(); } };
await both();
assert.equal(stored[0].answer.comment, 'Something else');
elsewhere('Yet another');
await both();
assert.equal(stored[0].answer.comment, 'Yet another');
assert.same([state.id, nodes['#reply'].value], ['L1', 'It bends well, and is light']);
assert.match(storedHTML(state.ask), /Yet another/);
useStored(state.ask);
assert.equal(nodes['#reply'].value, 'Yet another');
assert.ok(!storedHTML(state.ask).includes('use-stored'));
undo();
assert.equal(nodes['#reply'].value, 'It bends well, and is light');
// Only the choice of one's own puts it in the other's place, and only of the one that was shown.
keepMine(state.ask);
assert.equal(nodes['#reply'].value, 'It bends well, and is light');
assert.ok(!storedHTML(state.ask).includes('keep-mine'));
elsewhere('One more');
await both();
assert.equal(stored[0].answer.comment, 'One more');
// The choice outlives a look at another ask.
keepMine(state.ask);
await openAsk('L2');
await openAsk('L1');
await store();
assert.equal(stored[0].answer.comment, 'It bends well, and is light');

// Sent instead, it goes the same way, its marks with it: refused, nothing of it is on the ask.
await openAsk('L1');
state.marks = [...state.marks, pin('b')];
changed();
elsewhere('The last one');
await readStored();
log.length = 0;
await answer('marks');
await turns();
assert.same([did('ask_mark').length, did('ask_answer')[0].marks.length, state.dirty, state.marks.length], [0, 2, true, 2]);
assert.equal(stored[0].answer.comment, 'The last one');
keepMine(state.ask);
const before = structuredClone(stored);
await answer('marks');
assert.same([did('ask_mark').length, stored.length], [0, 0]);
stored = before;
await readStored();

// Several go at once: one the desk refuses stays, with why.
await openAsk('L2');
state.selected = 'Oak';
await store();
state.ticked = new Set(['L1', 'L2']);
await sendTicked();
assert.same(did('stored_send')[0].asks.map(it => [it.desk, it.id]), [['lamps', 'L1'], ['lamps', 'L2']]);
assert.same([...state.stored.keys()], ['L2']);
assert.equal(state.stored.get('L2').refused, 'the ask has a new round');

// Of a new round's answer only the words are kept: the choice was between what the last one showed.
asks.L2 = ask('L2', 2);
elsewhere('Not the dark one');
await refresh();
await openAsk('L2');
await readStored();
assert.same([state.round, state.selected, nodes['#reply'].value], [2, null, 'Not the dark one']);

// Pressed twice with nothing written, and one stored elsewhere not read yet: the first is refused and shows it, the second sends nothing of it.
asks.L3 = ask('L3', 1);
await refresh();
await openAsk('L3');
stored = [...stored, {desk: 'lamps', id: 'L3', round: 1, change: ++change, marks: [], answer: {verdict: 'marks', options: [], comment: 'Not this, far too dark', answers: {}, attachments: []}}];
for (const press of [1, 2]) { await answer('accept'); await turns(); }
assert.equal(nodes['#reply'].value, '');
assert.match(storedHTML(state.ask), /use-stored.*keep-mine.*far too dark/);
assert.ok(stored.some(it => it.id === 'L3'));
