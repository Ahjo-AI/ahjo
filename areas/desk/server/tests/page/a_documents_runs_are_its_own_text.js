const unesc=s=>s.replace(/&(amp|lt|gt|quot|#39);/g,(_,c)=>({amp:'&',lt:'<',gt:'>',quot:'"','#39':"'"})[c]);
const runs=html=>[...html.matchAll(/<span data-o="(\d+)"[^>]*>([^<]*)<\/span>/g)].map(m=>[+m[1],unesc(m[2])]);
const old=`# Vision <draft>

A *small* game; you **build** things & "trade" them. Then you rest.
It ends with a [map](design/map.md) and \`code\`.

- One thing
- Two things, ordered
  1. nested

| A | B |
|---|---|
| x | y |

> Quoted words.

\`\`\`
raw <text>
\`\`\`
`;
// Every run holds exactly the source it claims, in order, without overlap: marks map 1:1 to offsets.
let at=0;
const html=docHTML(old);
for(const [o,t] of runs(html)){assert.equal(old.slice(o,o+t.length),t);assert.ok(o>=at,'runs overlap at '+o);at=o+t.length;}
for(const w of ['Vision <draft>','small','build','things & "trade" them.','map','code','nested','Quoted words.','raw <text>'])assert.ok(runs(html).some(([,t])=>t.includes(w)),w);
assert.ok(!runs(html).some(([,t])=>/\*\*|\[|\]\(|^#/.test(t)),'markup is not text');
// A tap takes the sentence; narrow to the phrase, widen to the paragraph.
const p='One, two; three. Four five.';
const i=p.indexOf('two');
assert.same(unitAt(p,i,'sentence'),[0,16]);
assert.equal(p.slice(...unitAt(p,i,'phrase')),'two');
assert.equal(p.slice(...unitAt(p,p.indexOf('five'),'sentence')),'Four five.');
assert.same(unitAt(p,i,'paragraph'),[0,p.length]);
// A tap on marked text is a tap on its innermost mark; a new mark on the same words replaces the old.
const big={id:'a',kind:'strike',start:10,end:90,text:''},small={id:'b',kind:'note',start:20,end:30,text:'x'},pin={id:'c',kind:'pin',x:.5,y:.5};
assert.equal(markAt([big,small,pin],25).id,'b');
assert.equal(markAt([big,small,pin],50).id,'a');
assert.equal(markAt([big,small,pin],95),undefined);
assert.same(placeMark([big,small,pin],{id:'d',kind:'tick',start:10,end:90,text:''}).map(m=>m.id),['b','c','d']);
assert.same(placeMark([big,small,pin],{id:'f',kind:'strike',start:20,end:30,text:''}).map(m=>m.id),['a','b','c','f']);
assert.same(placeMark([big,small,pin],{id:'g',kind:'note',start:20,end:30,text:'y'}).map(m=>m.id),['a','c','g']);
assert.same(placeMark([big,small,pin],{id:'e',kind:'tick',start:10,end:30,text:''}).map(m=>m.id),['a','b','c','e']);
// Next round: kept, removed and added pieces rebuild both texts; old marks find their new place.
const now=old.replace('A *small* game','A *large* game').replace(' Then you rest.','').replace('- Two things, ordered\n','- Two things, ordered\n- Three\n');
const segs=docDiff(old,now);
assert.equal(segs.filter(g=>g.t!=='+').map(g=>old.slice(g.p,g.p+g.n)).join(''),old);
assert.equal(segs.filter(g=>g.t!=='-').map(g=>now.slice(g.o,g.o+g.n)).join(''),now);
for(const g of segs.filter(g=>g.t==='='))assert.equal(old.slice(g.p,g.p+g.n),now.slice(g.o,g.o+g.n));
assert.ok(segs.some(g=>g.t==='-'&&old.slice(g.p,g.p+g.n).includes('Then you rest')));
assert.ok(segs.some(g=>g.t==='+'&&now.slice(g.o,g.o+g.n).includes('Three')));
const s=old.indexOf('trade'),kept=mapOld(segs,s,s+5);
assert.same(kept,[{attr:'o',s:now.indexOf('trade'),e:now.indexOf('trade')+5}]);
assert.ok(mapOld(segs,old.indexOf('small'),old.indexOf('small')+5).some(x=>x.attr==='p'));
assert.equal(followed({kind:'strike',start:old.indexOf('Then'),end:old.indexOf('rest.')+5},segs,now),'changed');
assert.equal(followed({kind:'tick',start:s,end:s+5},segs,now),'unchanged');
assert.equal(followed({kind:'rewrite',start:old.indexOf('small'),end:old.indexOf('small')+5,text:'large'},segs,now),'as written');
// A text ask's verdict is Move on or Another round; image asks keep their words.
const page={doc:{text:old}},shot={};
assert.equal(verdictWord(page,'accept'),'Move on');
assert.equal(verdictWord(page,'send back'),'Another round');
assert.equal(verdictWord(shot,'accept'),'Accepted');
assert.equal(verdictWord(shot,'send back'),'Sent back');
assert.match(gradeHTML({doc:{text:old},answer:{verdict:'accept',comment:'',at:'2026-10-19T00:00:00Z'}}),/Move on<\/span>/);
assert.equal(answerLine({doc:{text:old},status:'answered',answer:{verdict:'send back'}}),'Another round');
// Rendering the new round with the diff keeps the run invariant for both texts.
const ins=segs.filter(g=>g.t==='+').map(g=>[g.o,g.o+g.n]);
for(const [o,t] of runs(docHTML(now,{ins})))assert.equal(now.slice(o,o+t.length),t);
// The desk counts characters and the page units: a mark after an emoji stays on its words both ways.
const doc={text:'A \u{1F56F} lamp \u{1F56F}\u{1F56F} burns'},stored=[{id:'m',kind:'note',start:4,end:8,text:'x'},{id:'p',kind:'pin',media:'m1',points:[[0,0]]}];
const opened=askOf({id:'L1',doc,marks:stored,history:[]});
assert.equal(doc.text.slice(opened.marks[0].start,opened.marks[0].end),'lamp');
assert.same(sentMarks(opened.marks,opened),stored);
