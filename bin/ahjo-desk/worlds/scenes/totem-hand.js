// Totem, look B: the shaman's hand on the stone. The light is foxfire, lichen yellow-green, and it starts at the palm.
WORLDS.scene = {
  name: 'Totem', images: ['back.webp', 'fore.webp'], places: {stage:{cam:[0,0,1],sun:[.59,.943],subj:[0,0,0,0]}},
  scene: PAINTED + `
float fox(vec3 c){return smoothstep(.10,.55,min(c.r,c.g)-c.b)*smoothstep(-.02,.05,c.g-c.r);}
// Light leaving the palm in slow rings.
float ring(float d,float k){return .5+.5*sin(t*.9-d*k);}
vec3 scene(vec2 p){
  vec2 u,w; rooms(p,.50,.69,.90,u,w); const vec2 HAND=vec2(.783,.658); const vec3 FX=vec3(.74,.92,.26);
  float br=ring(0.,0.);
  // The wood behind. Its two small stones answer after the hand.
  vec3 c=back(u); float d1=length(u-vec2(.303,.565)),d2=length(u-vec2(.44,.64)), late=.5+.5*sin(t*.9-3.4), later=.5+.5*sin(t*.9-4.4);
  float far=fox(c*1.7)*smoothstep(.12,.05,min(d1,d2)), wk=d1<d2?late:later; c+=FX*far*(.05+.55*wk); c+=FX*(exp(-d1*20.)*late+exp(-d2*26.)*later*.8)*.10;
  float m=length((u-sun)*vec2(1.,1.2)); float cl=fbm3(vec2(u.x*5.-t*.05,u.y*9.)); c*=1.+.35*(cl-.5)*exp(-m*5.); c+=vec3(.55,.62,.68)*exp(-m*9.)*.10*(.7+.6*cl);
  vec3 mc=mix(vec3(.30,.37,.38),vec3(.50,.62,.34),exp(-length(u-vec2(.72,.50))*3.4)*(.35+.65*br)*.8);
  c=over(c,mc,bank(u,.52,.075,1.7,.028,2.)*.55+bank(u,.38,.080,1.5,.040,7.)*.55);
  // Foxfire wanders between the trunks.
  for(int i=0;i<11;i++){float k=float(i),sz=.0016+.0016*h1(k*7.7); vec2 q=vec2(h1(k*3.1+1.),.34+.44*h1(k*5.3+2.));
    q+=vec2(sin(t*(.10+.07*h1(k))+k*2.4)*.050,sin(t*(.13+.08*h1(k+9.))+k*1.7)*.030); float e=length(u-q),on=.35+.65*pow(.5+.5*sin(t*(.4+.5*h1(k+4.))+k*2.),2.);
    c+=FX*on*(smoothstep(sz,sz*.3,e)*.9+exp(-e*95.)*.30+exp(-e*26.)*.05);}
  // The shaman, the stone and the ground.
  float hem=smoothstep(.42,.14,w.y)*smoothstep(.40,.46,w.x)*smoothstep(.74,.66,w.x)*.0030*sin(t*.85+w.x*16.+w.y*5.);
  float fern=(smoothstep(.62,.82,w.x)*smoothstep(.52,.34,w.y)*smoothstep(.12,.26,w.y)+smoothstep(.42,.30,w.x)*smoothstep(.02,.16,w.y))*.0030*sin(t*.8+w.x*11.+w.y*8.);
  vec4 f=fore(w+vec2(hem+fern,0.)); vec3 fc=f.rgb; float dh=length((w-HAND)*vec2(1.,.8)), g=fox(fc), on=ring(dh,15.);
  float bright=smoothstep(.50,.80,lum(fc))*g; // the signs themselves, over the light they throw
  float amp=mix(.72+.42*br,.55+.90*on,bright);
  fc*=1.-.30*smoothstep(.24,.0,w.y); fc=mix(fc,fc*amp,sat(g*1.2));
  c=over(c,fc,f.a);
  float st=smoothstep(.63,.70,w.x);
  c+=FX*f.a*st*exp(-dh*9.)*(.05+.13*br);
  vec4 b=foreLod(w,5.); c+=FX*fox(b.rgb)*b.a*st*smoothstep(.36,.50,w.y)*(.04+.12*on);
  c=over(c,mc*.9,bank(w,.13,.050,1.5,.045,4.)*.22+bank(w,.30,.050,1.7,.030,6.)*.12*(1.-f.a*.6));
  return c;
}`};
