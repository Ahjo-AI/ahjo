renderDetail = () => {}; renderMarks = () => {}; renderInbox = () => {};
const said = []; notify = text => said.push(text);
const ask = (revision, more) => ({id: 'L1', round: 1, revision, kind: 'look', title: 'T', status: 'open', media: [], options: [], marks: [], comments: [], history: [], ...more});
const line = (revision, status) => ({id: 'L1', round: 1, revision, kind: 'look', status, title: 'T'});
showAsk(askOf(ask(1)), false);

// Of two lists and two reads of the ask, the older one comes last.
const waiting = [];
call = command => new Promise(done => waiting.push([command, done]));
const first = refresh(), second = refresh();
waiting[1][1]({asks: [line(3, 'answered')], change: 3});
await turns();
waiting[2][1](ask(3, {status: 'answered', answer: {verdict: 'accept', comment: 'yes'}}));
await second;
waiting[0][1]({asks: [line(2, 'open')], change: 2});
await first;
assert.equal(state.asks[0].status, 'answered');
assert.equal(current().answer.comment, 'yes');
take(askOf(ask(2)));
assert.equal(current().revision, 3);

// The ask is opened again: a read begun before the change comes after it.
call = async () => ask(2);
await openAsk('L1');
assert.equal(current().revision, 3);
// Another changed while it was read, and the list says so already.
const reads = [1, 5];
state.asks.push({...line(5, 'open'), id: 'L2'});
call = async (command, {id}) => ({...ask(reads.shift()), id});
await openAsk('L2');
assert.equal(current().revision, 5);

// An answer is said to be saved once the desk has said so, and else keeps its words.
nodes['#reply'] = {...node(), value: 'my words'};
said.length = 0;
let answered, given;
call = (command, asked) => command === 'ask_answer' ? new Promise((done, failed) => { given = asked; answered = failed; }) : Promise.reject(Error('away'));
const sending = answer('accept');
await turns();
assert.same(said, []);
// The desk knows by this that the session that asked is still to be told.
assert.equal(given.via, 'the browser page');
answered(Error('the desk is away'));
await sending;
assert.same(said, ['Not saved: the desk is away']);
assert.equal(nodes['#reply'].value, 'my words');

// A comment that is sent leaves the words of the ask opened meanwhile alone.
let commented;
call = (command, {id}) => command === 'ask_comment' ? new Promise(done => commented = done) : command === 'ask_list' ? Promise.resolve({asks: state.asks, change: state.change}) : Promise.resolve({...ask(9), id});
const commenting = comment();
await turns();
await openAsk('L1');
nodes['#reply'].value = 'words on L1';
commented({});
await commenting;
assert.equal(nodes['#reply'].value, 'words on L1');
assert.equal(JSON.parse(kept.get(draftKey('L2', 1))).text, '');
assert.equal(kept.get(draftKey('L1', 1))?.includes('my words') || false, false);
