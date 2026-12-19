const a={id:'L9',kind:'hands',status:'open',links:{in:'http://c/?files=%2Fj%2Fin',out:'http://c/?files=%2Fj%2Fout',guide:'http://g'},
  check:{ok:false,summary:'FAIL: loose ends',at:'2026-10-22T10:00:00Z',lines:[{ok:true,text:'NOTE.txt has a source'},{ok:false,text:'Hood.glb has loose ends <_end>: untick Add Ends'}]}};
const html=handsHTML(a);
assert.match(html,/href="http:\/\/c\/\?files=%2Fj%2Fin"[^>]*>Download from in\//);
assert.match(html,/Upload to out\//);
assert.match(html,/Check failed[\s\S]*loose ends &lt;_end&gt;[\s\S]*1 thing in order/);
assert.match(handsHTML({...a,check:{ok:true,summary:'PASS: 9 checks',at:a.check.at,lines:[{ok:true,text:'x'}]}}),/check pass[\s\S]*Check passed/);
state.marks=[];state.id='L9';state.ask={...a,check:{running:true,at:a.check.at}};
renderDock();assert.match(nodes['#dock'].innerHTML,/Can't do this[\s\S]*disabled>Checking…/);
assert.match(handsHTML(state.ask),/Checking out\//);
state.ask=a;renderDock();assert.match(nodes['#dock'].innerHTML,/id="go" class="primary">Done/);
