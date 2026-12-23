// Totem, look A: two sign stones by the lake under the northern lights. The light is the signs' ice-cyan.
WORLDS.scene = {
  name: 'Totem', images: ['back.webp', 'fore.webp'], places: {stage:{cam:[0,0,1],sun:[.858,.762],subj:[0,0,0,0]}},
  scene: PAINTED + `
float green(vec3 c){return smoothstep(.03,.30,c.g-max(c.r,c.b*.86));}
float cyan(vec3 c){return smoothstep(.10,.42,min(c.g,c.b)-c.r);}
vec3 scene(vec2 p){
  vec2 u,w; rooms(p,.66,.49,.90,u,w); const float SH=.527;
  // The aurora: its own paint drifts sideways, and curtains of light run through it.
  float sky=smoothstep(SH+.13,SH+.20,u.y), au=green(backLod(u,4.5))*sky;
  vec3 c=mix(back(u),drift(u,vec2(.050,.012)*(.5+ns(u*3.)),.035),au);
  float ray=ns(vec2(u.x*26.+u.y*7.-t*.35,t*.10))*.65+ns(vec2(u.x*70.+u.y*16.+t*.5,t*.2+4.))*.35;
  float wave=.5+.5*sin(u.x*7.-t*.45+2.*ns(vec2(u.x*3.,t*.12)));
  float live=.62+.75*ray*(.55+.75*wave); c=mix(c,c*live*1.15,green(c)*sky);
  c+=vec3(.10,.55,.34)*au*pow(ray,2.)*wave*.30;
  // Small stars between the painted ones, and the moon's ring.
  c+=vec3(.75,.85,1.)*stars(u,.030)*sky*(1.-au)*smoothstep(.30,.12,lum(c))*.8;
  float d=length(u-sun); c+=vec3(.55,.62,.58)*(exp(-d*22.)*.22+exp(-d*7.)*.05)*(.9+.1*sin(t*.5));
  // The lake: it answers the lights above it.
  float z=max(SH-u.y,0.), water=smoothstep(.002,.012,z);
  vec3 lk=back(u+ripple(u,z)*2.2); float r=ns(vec2(u.x*9.-t*.2,z*60.+t*.8));
  c=mix(c,lk*(.80+.42*r)*(.80+.40*wave*water),water);
  float mo=exp(-pow(abs(u.x-sun.x)/(.012+z*.10),1.5)); c+=vec3(.75,.78,.66)*water*mo*smoothstep(.55,.85,ns(vec2(u.x*60.,z*170.-t*1.4)))*exp(-z*5.)*.55;
  vec3 mc=vec3(.30,.44,.52);
  c=over(c,mc,bank(u,SH-.004,.022,2.2,.030,3.)*.50+bank(u,SH-.10,.035,1.8,.045,8.)*.20);
  // The stones and the ground. Each sign breathes in its own time, and the snow at its foot with it.
  float side=smoothstep(.44,.50,w.x), br=.5+.5*sin(t*mix(.95,.72,side)+side*2.1), amp=.62+.40*br;
  float sway=smoothstep(.55,1.,w.y)*smoothstep(.26,.10,w.x)*.0030*sin(t*.7+w.y*9.);
  float heath=smoothstep(.30,.18,w.y)*.0014*sin(t*1.3+w.x*40.)*ns(w*30.);
  vec4 f=fore(w+vec2(sway+heath,0.)); f.a*=1.-smoothstep(0.,.12,narrow())*smoothstep(.27,.22,w.x)*smoothstep(.36,.44,w.y); // the big spruce steps out of a narrow room
  vec3 fc=f.rgb; float g=cyan(fc);
  float top=ns(vec2(w.x*9.-t*.10,1.))*.5+.5; fc+=f.rgb*vec3(.05,.34,.24)*wave*top*smoothstep(.30,.60,lum(f.rgb))*(1.-g)*.5;
  fc*=1.-.34*smoothstep(.26,.0,w.y); fc=mix(fc,fc*amp*vec3(1.,1.06,1.08),g);
  c=over(c,fc,f.a);
  // The signs' halo, on the stone and in the air.
  vec4 b4=foreLod(w,4.),b6=foreLod(w,6.);
  c+=vec3(.16,.90,.95)*(cyan(b4.rgb)*b4.a*.15+cyan(b6.rgb*1.5)*b6.a*.24)*amp*smoothstep(.10,.24,w.y);
  c=over(c,mc*.8,bank(w,.20,.045,1.6,.035,5.)*.16);
  return c;
}`};
