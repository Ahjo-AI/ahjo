const old = {id: 'L4', round: 1, revision: 3, title: 'First <shape>', question: 'Old question', status: 'answered', kind: 'look',
  media: [{id: 'm1', path: '/tmp/old.png'}], options: [], marks: [{id: 'p1', media: 'm1', kind: 'pin', points: [[.2, .3]], text: 'Old mark'}],
  comments: [{author: 'Robin', text: 'Old comment'}], answer: {verdict: 'send back', comment: 'Old feedback'}, history: []};
const latest = {id: 'L4', round: 2, revision: 4, title: 'Revised shape', status: 'open', kind: 'look', media: [], options: [], marks: [], comments: [], history: [old]};
const history = roundHistory(latest);
assert.match(history, /<details class="round-history"><summary>Round 1/);
assert.ok(!history.includes('<details open'));
for (const text of ['First &lt;shape&gt;', '/api/desk/shown/lamps/L4/1/m1', 'Old question', 'Old feedback', 'Old comment', 'Old mark']) assert.ok(history.includes(text), text);

renderDetail = () => {}; renderMarks = () => {}; renderInbox = () => {};
showAsk(askOf(old), false);
assert.equal(mediaURL(old.media[0]), '/api/desk/shown/lamps/L4/1/m1');
nodes['#reply'] = {...node(), value: 'Unsaved old words'};
state.dirty = true;
const line = a => ({id: a.id, round: a.round, revision: a.revision, status: a.status, kind: a.kind});
call = async command => command === 'ask_list' ? {asks: [line(latest)], change: 4} : latest;
await refresh();
assert.equal(state.round, 2);
assert.same(state.marks, []);
assert.equal(state.dirty, false);
assert.equal(JSON.parse(kept.get('ahjo-desk-draft-lamps-L4-r1')).text, 'Unsaved old words');
assert.equal(mediaURL(old.media[0]), '/api/desk/shown/lamps/L4/2/m1');
