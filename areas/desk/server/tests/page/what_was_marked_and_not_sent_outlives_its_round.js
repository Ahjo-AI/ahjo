renderMarks = () => {}; renderInbox = () => {};
renderDetail = (a, text = '') => { nodes['#reply'] = {...node(), value: text}; };
const said = []; notify = text => said.push(text);
const doc = {name: 'plan.md', text: 'The lamp is tall and green.'};
const ask = (round, more) => ({id: 'L1', round, revision: round, kind: 'look', title: 'T', status: 'open', media: [{id: 'm1', path: 'shots/lamp.png'}], options: [], marks: [], comments: [], history: [], doc, ...more});
const there = {id: 'a', kind: 'pin', media: 'm1', points: [[.1, .1]], text: 'the agent has this'};
const pin = {id: 'b', kind: 'pin', media: 'm1', points: [[.5, .25]], text: 'the rim'};
const cut = {id: 'c', kind: 'strike', start: 16, end: 26, text: ''};

// A new round comes while a mark's words are still being typed.
const first = ask(1, {marks: [there]});
showAsk(askOf(first), false);
state.marks = [there, {...pin, text: ''}, cut];
state.dirty = true;
nodes['#reply'].value = 'Shorter';
state.pending = state.marks[1];
nodes['#note'] = {...node(), value: 'the rim'};
const second = ask(2, {history: [{...first, status: 'superseded'}]});
take(askOf(second));

// All of it is in the answer to the new round, to be sent or stored, and each mark says where it was.
const text = nodes['#reply'].value;
assert.equal(text, 'Shorter\n\nRound 1, lamp.png · pin, 50% from the left and 25% from the top: the rim\nRound 1, Cut: “and green.”'.replace('“and green.”', `“${doc.text.slice(16, 26)}”`));
assert.same(state.marks, []);
assert.equal(said.length, 1);
// Drawn with the round it was made on.
const past = roundHistory(state.ask);
assert.match(past, /Not sent · lamp.png · pin: the rim/);
assert.match(past, /Not sent · Cut/);
assert.ok(!past.includes('Not sent · lamp.png · pin: the agent has this'));

// It is taken over once, and kept when the page is opened again.
showAsk(askOf(second), false);
assert.equal(nodes['#reply'].value, text);
assert.equal(said.length, 1);

// With the answer it is gone.
call = async command => command === 'ask_list' ? {asks: [], change: 0} : {};
await answer('marks');
assert.equal(kept.size, 0);

// A draft the browser will not keep stays in the page, says so, and warns whoever leaves.
showAsk(askOf(second), false);
said.length = 0;
const real = localStorage.setItem;
localStorage.setItem = () => { throw Error('full'); };
nodes['#reply'].value = 'Not to be lost';
saveDraft();
saveDraft();
assert.equal(said.length, 1);
assert.match(said[0], /cannot keep/);
assert.ok(isUnsafe());
showAsk(askOf(second), false);
assert.equal(nodes['#reply'].value, 'Not to be lost');
localStorage.setItem = real;
saveDraft();
assert.ok(!isUnsafe());
