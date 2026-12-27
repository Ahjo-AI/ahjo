renderMarks = () => {}; renderInbox = () => {};
renderDetail = (a, text = '') => { nodes['#reply'] = {...node(), value: text}; };
const said = []; notify = text => said.push(text);
const ask = (id, kind) => ({id, round: 1, revision: 1, kind, title: 'T', status: 'open', media: [], options: [], marks: [], comments: [], history: []});
const asks = {L1: ask('L1', 'completion'), L2: ask('L2', 'completion'), L3: ask('L3', 'look')};
let stored = [], refuses = null;
const log = [];
call = async (command, asked) => {
  log.push([command, asked]);
  if (command === 'ask_list') return {asks: Object.values(asks), change: 1};
  if (command === 'ask_show') return structuredClone(asks[asked.id]);
  if (command === 'stored_list') return {stored: structuredClone(stored), change: 1};
  if (refuses) throw Error(refuses);
  if (command === 'ask_answer') asks[asked.id].status = 'answered';
  if (command === 'stored_drop') stored = [];
  return {};
};
const did = command => log.filter(([name]) => name === command).map(([, asked]) => asked);
await refresh();

// Work closed waits for its undo, and opens again with what was written.
await openAsk('L1');
nodes['#reply'].value = 'Well lit';
await answer('close work');
assert.same([state.id, did('ask_answer').length, isUnsafe()], ['L2', 0, true]);
assert.same(visible().map(a => a.id), ['L3', 'L2']);
undo();
await turns();
assert.same([state.id, nodes['#reply'].value, isUnsafe()], ['L1', 'Well lit', false]);

// The next one closed lets the first go; one the desk refuses waits again.
await answer('close work');
Object.assign(state, {marks: [{id: 'a', kind: 'pin', media: 'm1', points: [[0, 0]]}], dirty: true});
await answer('close work');
await turns();
assert.same(did('ask_answer').map(it => [it.id, it.verdict, it.comment]), [['L1', 'close work', 'Well lit']]);
refuses = 'the desk is away';
await letGo();
assert.match(said.pop(), /L2 is not closed: the desk is away/);
// Its marks were in the one request that was refused.
assert.same([did('ask_mark').length, did('ask_answer').pop().marks.length], [0, 1]);
assert.same(visible().map(a => a.id), ['L3', 'L2']);
refuses = null;

// So does a stored answer that is dropped.
stored = [{desk: 'lamps', id: 'L3', round: 1, change: 7, marks: [], answer: {verdict: 'marks', options: [], comment: 'Dimmer', answers: {}, attachments: []}}];
await readStored();
await openAsk('L3');
dropStored('L3');
await readStored();
assert.same([storedAsks().length, nodes['#reply'].value, did('stored_drop').length], [0, '', 0]);
undo();
await turns();
assert.same([storedAsks().length, nodes['#reply'].value], [1, 'Dimmer']);
dropStored('L3');
await letGo();
assert.same(did('stored_drop').map(it => it.asks), [[{desk: 'lamps', id: 'L3', change: 7}]]);
assert.same([state.stored.size, state.dropping.size], [0, 0]);

// A key held down is one press.
let clicks = 0, stores = 0;
nodes['#just'] = {...node(), click: () => clicks++};
nodes['#go'] = {...node(), click: () => clicks++};
store = () => stores++;
const key = (key, repeat, more) => pressed({key, repeat, target: {tagName: 'DIV'}, preventDefault() {}, ...more});
for (const repeat of [false, true, true]) { key('Enter', repeat, {ctrlKey: true}); key('s', repeat, {ctrlKey: true}); }
assert.same([clicks, stores], [1, 1]);
for (const repeat of [false, true, true]) key('Enter', repeat);
assert.equal(clicks, 2);
