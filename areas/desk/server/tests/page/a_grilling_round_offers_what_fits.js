{
const hud={options:[{name:'1. Hairlines'},{name:'2. Vessels'}],recommend:'1: the lightest'};
assert.same(hud.options.map(o=>[letter(hud,o),label(hud,o)]),[['1','Hairlines'],['2','Vessels']]);
assert.ok(recommended(hud,hud.options[0])&&!recommended(hud,hud.options[1]));
const q1={id:'q1',title:'How is a log laid?',options:[{name:'Hammer'},{name:'Carry'}],recommend:'Carry'};
const old={round:1,questions:[q1,{id:'q2',title:'HUD',options:[]}],answer:{answers:{q1:{pick:'Hammer',comment:'lighter'}}}};
const a={id:'Q9',round:2,status:'open',history:[old],questions:[{id:'q1',title:'How is a log laid?',options:[{name:'Hammer'},{name:'Carry'}],recommend:'Carry'},{id:'q2',title:'HUD, again',was:'q2',options:[]},{id:'q3',title:'New one',options:[{name:'Yes'}],recommend:'Yes'}]};
assert.equal(followedUp(a,a.questions[0]).answer.pick,'Hammer');
assert.equal(followedUp(a,a.questions[1]).answer,null);
assert.equal(followedUp(a,a.questions[2]),null);
assert.match(prevHTML(a,a.questions[0]),/asked again as it was[\s\S]*You picked A: Hammer\. “lighter”/);
assert.match(prevHTML(a,a.questions[1]),/You skipped it/);
state.marks=[];state.grill={};state.id='Q9';state.ask=a;
const dock={innerHTML:''};
grillDock(a,dock);assert.match(dock.innerHTML,/Start at Q1[\s\S]*LGTM the rest/);assert.ok(!/Send/.test(dock.innerHTML));
state.grill={q1:{pick:'Hammer',comment:''}};
grillDock(a,dock);assert.match(dock.innerHTML,/Send answer · 1 of 3[\s\S]*LGTM the rest/);
state.grill={q1:{pick:'Hammer'},q3:{pick:'Yes'}};
grillDock(a,dock);assert.match(dock.innerHTML,/class="primary">Send answer · 2 of 3/);assert.ok(!/LGTM/.test(dock.innerHTML));
}
{
state.marks=[];state.grill={};state.changing=false;
const withOptions={id:'L1',round:1,status:'open',kind:'grill',title:'When a lamp breaks',media:[],options:[],questions:[
  {id:'q1',title:'What does it cost?',question:'A broken shade.',media:[],recommend:'B',
   options:[{name:'A. Nothing',why:'Glue it',media:[{id:'m1',path:'/w/a.mp4',caption:'It falls'}]},{name:'B. A new one',why:'A trip',media:[]}]},
  {id:'q2',title:'How does it look?',question:'',media:[],recommend:'A',options:[{name:'A. Frost',why:''},{name:'B. Dark',why:''}]}]};
const noOptions={id:'L2',round:1,status:'open',kind:'grill',title:'The lake',media:[],options:[],questions:[
  {id:'q1',title:'Is this the lake?',question:'Our own water.',media:[{id:'m1',path:'/w/lake.jpg',caption:'At sunset'}],recommend:'',options:[]},
  {id:'q2',title:'Anything about the look?',question:'',media:[],recommend:'',options:[]}]};
for(const a of [withOptions,noOptions]){
  state.ask=a;state.id=a.id;
  const html=grillHTML(a);
  assert.equal((html.match(/<section class="gq /g)||[]).length,a.questions.length,a.id+': one section per question');
  a.questions.forEach((q,i)=>{
    assert.ok(html.includes(esc(q.title)),a.id+' shows '+q.title);
    assert.ok(html.includes(`data-gwords="${q.id}"`),a.id+' '+q.id+' has a box for words');
    for(const o of q.options)assert.ok(html.includes(`data-gpick="${q.id}" data-name="${esc(o.name)}"`),a.id+' '+q.id+' offers '+o.name);
    if(!q.options.length)assert.ok(html.includes('Your answer to Q'+(i+1)),a.id+' '+q.id+' asks for words');
  });
  const dock={innerHTML:''};grillDock(a,dock);
  assert.ok(!/No<|Yes<|back-out/.test(dock.innerHTML),a.id+': the dock answers questions, not Yes or No');
}
assert.match(grillHTML(noOptions),/\/api\/desk\/shown\/lamps\/L2\/1\/m1\?small=true/);
// One that is sent without questions is no grilling round.
assert.equal(askOf({id:'L3',questions:[],history:[]}).questions,undefined);
}
