// Srv: the tree of metal at the core of the mountain, two ravens before it. The light is the rose sap that rises in its trunk.
WORLDS.scene = {
  sun:[.62,.62],
  scene: PAINTED + `
// The painted light: rose to white, brighter than the stone round it.
float glow(vec3 c){return smoothstep(.42,.86,lum(c))*smoothstep(-.02,.10,c.r-c.g);}
vec3 scene(vec2 p){
  vec2 u,w; rooms(p,.5,.5,1.,u,w);
  // The ravens' limb grows out of the roots, so both layers keep one place; a narrow room looks right, to the smith and the anvil.
  float as=res.x/res.y; if(as<1.) u.x+=max(.95-as*.5-.5,0.); w=u;
  const vec3 ROSE=vec3(1.,.62,.72);
  // Sap climbs the trunk and runs out along the channels: slow waves of light, always over the paint.
  vec3 c=back(u); float g=glow(c), tr=exp(-pow((u.x-sun.x)/.16,2.));
  float climb=.5+.5*sin(u.y*17.-t*.7854+1.6*ns(u*vec2(7.,5.))), br=.5+.5*sin(t*.7854);
  c*=1.+g*mix(-.10+.20*br,-.16+.36*climb,tr);
  c+=ROSE*glow(backLod(u,5.)*1.15)*(.05+.10*mix(br,climb,tr));
  // The hall's haze drifts between the floors.
  vec3 mc=mix(vec3(.30,.22,.32),vec3(.86,.55,.62),exp(-length((u-sun)*vec2(1.3,.8))*3.));
  c=over(c,mc,bank(u,.40,.080,1.6,.030,2.)*.34+bank(u,.22,.070,1.8,.040,6.)*.34+bank(u,.66,.10,1.4,.025,9.)*.16);
  // The branch, the ravens and the rock, their edges lit when the sap is high.
  vec4 f=fore(w); vec3 fc=f.rgb*(.92+.12*br); vec2 l=normalize(sun-w); float rim=sat(f.a-fore(w+l*.007).a)*smoothstep(.45,.62,w.x); // not on the rock, where it reads as an outline
  fc+=ROSE*rim*(.10+.16*br);
  c=over(c,fc,f.a);
  c=over(c,mc*.7,bank(w,.06,.060,1.5,.040,4.)*.30);
  return c;
}`};
