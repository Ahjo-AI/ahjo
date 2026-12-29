// Until the session has heard, and never on a later round; the one chosen is where a Desk app tells it.
let untold = [{id: 'L1', round: 1, session: 'lamp-maker'}];
const log = [];
call = async (command, asked) => {
  log.push([command, asked]);
  if (command === 'untold_list') return {asks: untold};
  if (command === 'stored_list') return {askers: ['lamp-maker', 'shade-maker']};
  if (command === 'ask_take') untold = [];
  return {};
};
const shown = () => nodes['#untold'].innerHTML;
const box = nodes['#untold'] = node();
state.id = 'L1';
state.ask = {id: 'L1', round: 1, status: 'answered'};
await readUntold();
await turns();
assert.match(shown(), /lamp-maker has not been told of your answer yet/);
assert.match(shown(), /<option>shade-maker/);
untold = [{...untold[0], telling: 'unsure'}];
await readUntold();
assert.match(shown(), /may not have been told/);
assert.ok(!shown().includes('<form'), 'only the app tells that one again');
state.ask = {...state.ask, round: 2};
await readUntold();
assert.equal(shown(), '');
state.ask = {...state.ask, round: 1};
await tellSession('L1', 'shade-maker');
assert.same(log.find(([name]) => name === 'ask_take')[1], {ids: ['L1'], session: 'shade-maker'});
assert.equal(shown(), '', 'told, it says nothing');
