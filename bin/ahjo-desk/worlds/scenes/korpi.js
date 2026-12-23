// Korpi in painted layers: the valley and the ledge are paintings, everything that lives is code.
WORLDS.scene = {
  name: 'Korpi', images: ['back.webp', 'fore.webp'], places: {stage:{cam:[0,0,1],sun:[.876,.752],subj:[0,0,0,0]}},
  scene: `
uniform sampler2D im0,im1;
vec3 back(vec2 u){return texture(im0,vec2(u.x,1.-u.y)).rgb;}
vec4 fore(vec2 u){return texture(im1,vec2(u.x,1.-u.y));}
float lum(vec3 c){return dot(c,vec3(.3,.6,.1));}
// Where the painting is open water: bright or blue, below the horizon, off the village and the shores.
float wet1(vec2 u){vec3 c=back(u);float z=.735-u.y;return smoothstep(.004,.016,z)*smoothstep(.27,.40,lum(c)+.55*max(c.b-c.r,0.))*smoothstep(.46,.56,u.x+z*.10)
  *(1.-smoothstep(.02,.0,abs(u.x-.66)-.105)*smoothstep(.02,.0,abs(u.y-.43)-.065));}
float wet(vec2 u){float e=.004;return min(min(wet1(u+vec2(e,0)),wet1(u-vec2(e,0))),min(wet1(u+vec2(0,e)),wet1(u-vec2(0,e))));}
vec3 scene(vec2 p){
  float as=res.x/res.y; vec2 u=(as>1.?vec2(p.x/as,p.y/as):p)+.5, w=u;
  // A narrow room recomposes: the valley slides to keep the sun, the ledge to keep Ahti.
  if(as<1.){u.x+=clamp(.876-.36*as,.5,1.-as*.5)-.5; w.x+=clamp(.345+.10*as,as*.5,.5)-.5;}
  const float HZ=.735;
  float d=length((u-sun)*vec2(1.,1.25));
  // Clouds drift: the sky is drawn twice, half a turn apart, and the one that has gone too far fades out.
  float sk=smoothstep(HZ+.012,HZ+.10,u.y); float a=fract(t*.02), b=fract(t*.02+.5); vec2 fl=vec2(.055,.006)*sk*(.6+.8*ns(u*4.));
  vec3 c=mix(back(u-fl*(a-.5)),back(u-fl*(b-.5)),abs(a*2.-1.));
  // The lake moves where the painting is water.
  float z=max(HZ-u.y,0.), ir=1./(z+.05), water=wet(u);
  float n=ns(vec2(u.x*ir*4.,ir*11.+t*.55))-.5, n2=ns(vec2(u.x*ir*13.-t*.2,ir*34.-t*.9))-.5;
  vec2 rp=u+vec2(n*.006+n2*.004,n2*.0045)*(.20+z*2.); water*=wet(rp);
  c=mix(c,back(rp)*(1.+n2*.30),water);
  c+=vec3(1.,.62,.24)*water*smoothstep(.10,.42,n+n2)*exp(-pow(abs(u.x-sun.x)/(.045+z*.20),1.5))*exp(-z*2.4)*.80;
  // Dusk comes down over the woods; the sun keeps its own.
  float dusk=1.-exp(-d*1.9); c=mix(c,pow(c,vec3(1.22,1.16,1.12))*vec3(.70,.80,.84),dusk*.85);
  float br=.5+.5*sin(t*.42)*.6+.2*sin(t*.97);
  c+=vec3(1.,.52,.17)*exp(-d*6.)*(.20+.13*br)+vec3(.9,.36,.08)*exp(-d*2.2)*(.07+.04*br);
  // Mist between the rows of the wood, thicker low and left.
  float g=exp(-d*2.2); vec3 mc=mix(vec3(.38,.44,.45),vec3(1.,.70,.42),g*1.3);
  for(int i=0;i<3;i++){float k=float(i), y=.60-.145*k-(u.x-.3)*.13; float m=mist(vec2(u.x*1.5+k*2.7,u.y*1.4+u.x*.18),2.1-.3*k,.022+.010*k);
    c=over(c,mc,m*exp(-pow((u.y-y)/(.050+.018*k),2.))*(.62-.07*k)*smoothstep(1.,.45,u.x-.12*k)*(1.-water*.8));}
  // Smoke from the village, and its hearths.
  for(int j=0;j<2;j++){vec2 v=u-(j==0?vec2(.640,.488):vec2(.755,.468)); float s=max(v.y,0.), x=v.x-s*.16+.012*sin(s*42.-t*.7+float(j)*2.)*sat(s*16.);
    c=over(c,mix(vec3(.62,.60,.56),vec3(1.,.74,.48),.45),step(0.,v.y)*smoothstep(.003+s*.13,.0,abs(x))*exp(-s*13.)*(.45+.75*ns(vec2(x*120.,s*46.-t*1.1)))*.55);}
  for(int j=0;j<4;j++){vec2 v=u-(j==0?vec2(.622,.421):j==1?vec2(.672,.430):j==2?vec2(.741,.447):vec2(.762,.421)); float w=.75+.25*ns(vec2(t*1.7,float(j)*9.));
    c+=vec3(1.,.55,.17)*w*(.50*smoothstep(.0030,.0008,max(abs(v.x),abs(v.y)*.8))+.24*exp(-length(v)*70.));}
  // The ledge, the stone and Ahti, lit from where the sun stands now.
  float sway=(1.-smoothstep(.02,.30,w.y))*.0028*sin(t*1.1+w.x*24.)*ns(w*30.); float cl=smoothstep(.045,.0,abs(w.x-.345)-.030)*smoothstep(.07,.0,abs(w.y-.42)-.05)*.0017*sin(t*.9+w.y*32.);
  vec2 fu=w+vec2(sway+cl,0.); vec4 f=fore(fu); if(f.a>.003){vec2 l=normalize(sun-u); float e=.0045;
    float rim=0.;for(int i=1;i<=3;i++)rim+=f.a-fore(fu+l*e*float(i)*.8).a; rim=sat(rim/3.);
    vec3 fc=f.rgb; fc=mix(fc,pow(fc,vec3(1.3,1.22,1.18))*vec3(.60,.66,.68),.90);
    fc*=1.-.42*smoothstep(.34,.0,w.y); fc+=f.rgb*vec3(1.,.50,.18)*(.24+.10*br)*smoothstep(.30,.62,lum(f.rgb))*exp(-d*.7);
    fc+=vec3(1.,.55,.20)*rim*(.62+.20*br)*exp(-d*.35);
    c=over(c,fc,f.a);}
  c=over(c,mc*.62,mist(u*vec2(1.2,1.4)+9.,1.6,.040)*exp(-pow((u.y-.27-.06*(1.-u.x))/.050,2.))*.17*(1.-f.a*.55));
  return c;
}`};
