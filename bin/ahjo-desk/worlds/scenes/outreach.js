// Outreach: Ahjo's ravens leave the mountain at first light with the news. The light is the coral dawn, and the seal on each letter.
WORLDS.scene = {
  sun:[.858,.760],
  scene: PAINTED + `
float seal(vec3 c){return smoothstep(.45,.85,lum(c))*smoothstep(.10,.35,c.r-c.b);}
// A peak that stands still in the drifting clouds: from its tip down by h, as wide as it is painted.
float peak(vec2 u,vec2 tip,float h,float k){float d=tip.y-u.y;return smoothstep(-.03,.0,d)*smoothstep(h+.05,h,d)*smoothstep(.045,.0,abs(u.x-tip.x)-d*k);}
vec3 scene(vec2 p){
  vec2 u,w; rooms(p,.62,.50,.80,u,w); const float HZ=.745;
  // The painted sky drifts; below it the sea of clouds goes the same way, slower. Rock and gate stand still.
  float rock=smoothstep(.44,.30,u.x+(u.y-.75)*.35);
  float sky=smoothstep(HZ+.01,HZ+.07,u.y)*(1.-rock);
  // The far raven is part of this painting: the sky leaves it alone, and it bobs by itself.
  float far=smoothstep(1.,.72,length((u-vec2(.685,.755))/vec2(.185,.105)));
  vec3 c0=back(u+vec2(0.,-.0035*far*sin(t*.7854+.8))); sky*=1.-far; float cl=smoothstep(.62,.50,u.y)*(1.-rock)*smoothstep(.30,.46,lum(c0));
  vec3 c=mix(c0,drift(u,vec2(.060,.010),.045),sky*.95); cl*=1.-sat(peak(u,vec2(.800,.478),.20,.85)+peak(u,vec2(.525,.290),.17,.80)+peak(u,vec2(.575,.565),.12,.90)+peak(u,vec2(.97,.135),.14,1.1));
  c=mix(c,drift(u,vec2(.026,.004),.045),cl*.75);
  // Dawn grows and sinks by a breath; the far water glitters under it.
  float br=.5+.5*sin(t*.7854), d=length((u-sun)*vec2(1.,1.4)); vec3 CO=vec3(1.,.52,.40);
  c+=CO*(exp(-d*9.)*(.10+.10*br)+exp(-d*3.)*.05*br)*(1.-rock);
  float z=max(HZ-u.y,0.); float way=exp(-pow(abs(u.x-sun.x)/(.02+z*.12),1.5))*smoothstep(.0,.01,z)*smoothstep(.20,.10,z);
  c+=vec3(1.,.66,.50)*way*smoothstep(.55,.85,ns(vec2(u.x*70.,z*190.-t*1.2)))*.40;
  c*=1.+seal(c0)*rock*.16*sin(t*1.5708+4.*ns(vec2(t*.6,2.))); // the fires at the gate
  vec3 mc=vec3(.60,.50,.56);
  c=over(c,mc,bank(u,.52,.050,1.6,.035,2.)*.30*(1.-rock*.6)+bank(u,.30,.080,1.4,.045,7.)*.40);
  // The near raven rides the air: the whole bird lifts, and the wings bend the more the further out.
  float lift=sin(t*.7854), arm=abs(w.x-.52), out1=smoothstep(.10,.55,arm);
  vec2 q=w+vec2(.0025*sin(t*.7854+1.),-.0060*lift-.016*out1*sin(t*.7854-1.2*arm)-.002*out1*sin(t*3.1416+w.x*34.));
  vec4 f=fore(q); vec3 fc=f.rgb*(.98+.06*br); float g=seal(fc);
  fc*=1.+g*(.10+.16*sin(t*.7854+2.));
  c=over(c,fc,f.a);
  vec4 b=foreLod(q,5.); c+=vec3(1.,.72,.36)*seal(b.rgb*1.6)*b.a*(.10+.10*sin(t*.7854+2.));
  c=over(c,mc*.8,bank(w,.08,.060,1.5,.055,5.)*.34);
  return c;
}`};
