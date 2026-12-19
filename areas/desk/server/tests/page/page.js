'use strict';
// A page with nothing in it but what the script asks for.
const nodes = {};
function node() { return {value: '', innerHTML: '', textContent: '', dataset: {}, style: {}, addEventListener() {}, removeEventListener() {}, remove() {}, append() {},
  querySelector: node, querySelectorAll: () => [],
  classList: {add() {}, remove() {}, toggle() {}, contains: () => false}, getBoundingClientRect: () => ({})}; }
globalThis.document = {body: {...node(), dataset: {desk: 'lamps', user: 'Robin', build: 'b1'}}, hidden: false,
  querySelector: s => nodes[s] ||= node(), querySelectorAll: () => [], createElement: node};
const kept = new Map();
globalThis.localStorage = {setItem: (k, v) => kept.set(k, v), getItem: k => kept.get(k) ?? null, removeItem: k => kept.delete(k)};
globalThis.history = {replaceState() {}};
globalThis.window = globalThis;
globalThis.scrollTo = () => {};
globalThis.setTimeout = () => 0;
globalThis.clearTimeout = () => {};
globalThis.structuredClone = v => v === undefined ? v : JSON.parse(JSON.stringify(v));
const assert = {
  ok(is, why) { if (!is) throw Error('not so: ' + (why || '')); },
  equal(a, b, why) { if (a !== b) throw Error(`${why || ''} ${JSON.stringify(a)} is not ${JSON.stringify(b)}`); },
  same(a, b) { assert.equal(JSON.stringify(a), JSON.stringify(b)); },
  match(text, re) { if (!re.test(text)) throw Error(`${re} is not in ${text}`); },
};
// Lets everything that can go on without an answer go on.
const turns = async () => { for (let i = 0; i < 20; i++) await null; };
