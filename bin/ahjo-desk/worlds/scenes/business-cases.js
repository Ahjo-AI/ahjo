// Business cases: the bronze bull on Wall Street after rain. The light is the pale sky on wet stone; lamps and windows stand in it.
WORLDS.scene = {
  sun:[.52,.80],
  scene: PAINTED + `
float lamp(vec3 c){return smoothstep(.40,.75,lum(c))*smoothstep(.03,.18,max(c.r,c.g)-c.b);}
vec3 scene(vec2 p){
  vec2 u,w; rooms(p,.55,.47,.92,u,w); const float ST=.335;
  // The man stands whole at the right edge, or in a narrow room not at all: never cut.
  float as=res.x/res.y, man=step(.78,as); if(as<1.){float m=man*max(.975-as*.5-.5,0.); u.x+=m; w.x+=m;} man=max(man,step(w.x,.80));
  // Low cloud goes by among the towers, thicker the higher.
  vec3 c0=back(u), c=c0; float high=smoothstep(.58,.95,u.y)*smoothstep(.18,.26,u.x);
  c=over(c,vec3(.27,.32,.42),mist(vec2(u.x*1.2+4.,u.y*1.1),1.9,.045)*high*.42*(1.-.8*lamp(c0)));
  // The street is wet: what it mirrors trembles, more the nearer it lies.
  float z=max(ST-u.y,0.), wet=smoothstep(.0,.03,z); vec3 st=back(u+ripple(u,z)*1.5);
  c=mix(c,st*(.93+.16*ns(vec2(u.x*8.,z*40.+t*.7854))),wet);
  // Lamps and windows, each with its own faint unrest.
  float g=lamp(c), k=ns(floor(u*vec2(26.,20.))+7.), am=.96+.10*sin(t*.7854*(1.+floor(k*2.))+k*40.);
  c*=mix(1.,am,g); c+=backLod(u,5.)*lamp(backLod(u,4.)*1.3)*.16*am;
  // Fine rain, far and near, and the steam over the street.
  for(int i=0;i<2;i++){float n=float(i),sc=mix(90.,46.,n); vec2 r=vec2(u.x*sc+u.y*sc*.10,u.y*mix(5.,3.,n)+t*mix(2.5,3.5,n)); float id=h2(floor(vec2(r.x,r.y))+n*31.);
    c+=vec3(.55,.64,.72)*step(.80,id)*smoothstep(.5,.0,abs(fract(r.x)-.5)*2.6)*smoothstep(.0,.5,fract(r.y))*smoothstep(1.,.6,fract(r.y))*.055;}
  vec3 mc=vec3(.36,.43,.48); c=over(c,mc,bank(u,.38,.050,1.8,.040,3.)*.40+bank(u,.60,.10,1.4,.025,8.)*.18);
  // The bull and the man, and the bull's breath.
  // The ground under them darkens: their own shape, pressed flat below the hooves.
  float sh=foreLod(w+vec2(0.,.022),4.).a*.55+foreLod(w+vec2(.01,.055),5.5).a*.45; c*=1.-.62*man*sh*smoothstep(.42,.32,w.y);
  vec4 f=fore(w); c=over(c,f.rgb*(.98+.05*sin(t*.7854)),f.a*man);
  vec2 n=w-vec2(.660,.305); float puff=.5+.5*sin(t*1.5708); float s=length(n*vec2(.7,1.3));
  c=over(c,vec3(.62,.68,.72),exp(-s*17.)*(.10+.34*puff)*(.35+.9*mist(n*3.+vec2(-t*.02,3.),2.4,.10)));
  c=over(c,mc*.9,bank(w,.17,.040,1.7,.045,5.)*.16);
  return c;
}`};
