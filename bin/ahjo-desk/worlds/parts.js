// Noise, mist, stars and drawn trees and stones for a scene, worked out from place and time alone.
// Scene coordinates: y is up, 0 is the horizon; the view's height is the camera's `zoom`.
window.PARTS = `#version 300 es
precision highp float;
uniform vec2 res; uniform float t; uniform vec3 cam; uniform float px;
uniform vec2 sun; uniform vec4 subj; uniform float calm;
out vec4 o;
#define sat(x) clamp(x,0.,1.)
float h1(float n){return fract(sin(n*127.1)*43758.5453);}
float h2(vec2 p){p=fract(p*vec2(123.34,345.45));p+=dot(p,p+34.345);return fract(p.x*p.y);}
float ns(vec2 p){vec2 i=floor(p),f=fract(p);f=f*f*(3.-2.*f);
  return mix(mix(h2(i),h2(i+vec2(1,0)),f.x),mix(h2(i+vec2(0,1)),h2(i+vec2(1,1)),f.x),f.y);}
const mat2 R=mat2(.8,.6,-.6,.8);
float fbm(vec2 p){float a=.5,s=0.;for(int i=0;i<5;i++){s+=a*ns(p);p=R*p*2.03+7.1;a*=.5;}return s;}
float fbm3(vec2 p){float a=.5,s=0.;for(int i=0;i<3;i++){s+=a*ns(p);p=R*p*2.03+7.1;a*=.5;}return s/.875;}
float edge(float d){return smoothstep(-px*.8,px*.8,d);}          // 1 inside, one pixel soft
float seg(vec2 p,vec2 a,vec2 b,float r0,float r1){vec2 q=p-a,d=b-a;float k=sat(dot(q,d)/dot(d,d));return mix(r0,r1,k)-length(q-d*k);}
// A land's skyline: height at x.
float land(float x,float seed,float f,float amp){return (fbm(vec2(x*f+seed*17.3,seed*3.1))-.47)*amp;}
// One spruce at the origin, h tall: the distance inside its outline.
float spruce(vec2 p,float h,float w,float seed){
  float q=p.y/h; if(q<-.05||q>1.02)return -1.;
  float sd=step(0.,p.x), ax=abs(p.x+sin(q*5.+seed)*h*.005)/h;
  float n=mix(13.,20.,h1(seed)), k=(q+ax*.55)*n*(1.+.25*q)+h1(seed+sd*3.)*1., i=floor(k), f=fract(k);
  float len=mix(.55,1.12,h1(i*1.7+seed*7.+sd*31.)), env=w*pow(max(1.-q,0.),.8)*(1.-.35*smoothstep(.16,.0,q));
  float hw=env*(.30+.70*len*pow(1.-f,.7)) + env*.34*(ns(vec2(ax*150.,q*120.)+seed)-.5);
  return (max(hw,.0045*(1.2-q))-ax)*h;
}
// A forest standing on a skyline. cell: distance between trees.
float forest(vec2 p,float seed,float f,float amp,float cell,float h){
  float d=-1.,i0=floor(p.x/cell);
  for(int j=-2;j<=2;j++){float i=i0+float(j),r=h1(i+seed*51.),x=(i+.5+(r-.5)*.9)*cell;
    float hh=h*mix(.45,1.,h1(i*3.7+seed));
    d=max(d,spruce(vec2(p.x-x,p.y-land(x,seed,f,amp)+hh*.06),hh,.2,i+seed));}
  return max(d,land(p.x,seed,f,amp)-p.y);
}
// A rough surface seen from the side: how it takes a light from direction l.
float relief(vec2 p,float f,vec3 l,float bump){float e=.012/f*6.;
  float a=fbm(p*f),b=fbm((p+vec2(e,0))*f),c=fbm((p+vec2(0,e))*f);
  return sat(dot(normalize(vec3((a-b)/e*bump/f,(a-c)/e*bump/f,1.)),normalize(l)));}
// A standing stone, foot at the origin, h tall. xy: across and up it; z: inside it.
vec3 menhir(vec2 p,float h,float w,float lean,float seed){
  float q=p.y/h; p.x-=lean*p.y; float wob=(fbm(vec2(q*3.2,seed))-.5)*.34+(ns(vec2(q*17.,seed+4.))-.5)*.05;
  float hw=h*w*(1.-.38*q-.12*q*q), x=p.x-wob*h*w;
  float top=h*(1.-.16*pow(abs(x/(h*w)+.18),1.7)-.05*ns(vec2(x/h*14.,seed)));
  float d=min(hw-abs(x),(top-p.y)*.8); d=min(d,p.y+h*.1);
  return vec3(x/hw,q,d);
}
float mist(vec2 p,float f,float drift){return smoothstep(.38,.86,fbm3(vec2(p.x*f-t*drift,p.y*f*3.6+t*drift*.3)));}
float stars(vec2 p,float cell){vec2 g=floor(p/cell),f=fract(p/cell)-.5;float r=h2(g+3.);vec2 c=(vec2(h2(g+9.),h2(g+21.))-.5)*.7;
  float tw=.65+.35*sin(t*(1.+3.*h2(g+5.))+r*40.);return step(.72,r)*tw*pow(sat(1.-length(f-c)*cell/(px*(.9+1.6*pow(h2(g+2.),6.)))),1.2)*(.35+.65*h2(g+8.));}
vec3 over(vec3 a,vec3 b,float k){return mix(a,b,sat(k));}
`;
window.FRAME = `
void main(){vec2 p=cam.xy+(gl_FragCoord.xy-.5*res)/res.y*cam.z;vec3 c=scene(p);
 o=vec4(pow(max(c,0.),vec3(1.)),1.);}`;
// The brush: every pixel takes the calmest patch beside it (a Kuwahara filter), then canvas grain.
window.BRUSH = `#version 300 es
precision highp float; uniform sampler2D src; uniform vec2 res; uniform float rad; out vec4 o;
float h2(vec2 p){p=fract(p*vec2(123.34,345.45));p+=dot(p,p+34.345);return fract(p.x*p.y);}
void main(){vec2 u=gl_FragCoord.xy/res,e=1./res;vec3 best=vec3(0);float mn=1e9;
 if(rad<.5){best=texture(src,u).rgb;}else{
 for(int s=0;s<4;s++){vec2 d=vec2(s%2==0?1.:-1.,s<2?1.:-1.);vec3 m=vec3(0),v=vec3(0);
  for(int i=0;i<=3;i++)for(int j=0;j<=3;j++){vec3 c=texture(src,u+d*vec2(i,j)*e*rad/3.).rgb;m+=c;v+=c*c;}
  m/=16.;v=abs(v/16.-m*m);float k=v.r+v.g+v.b;if(k<mn){mn=k;best=m;}}
 best=mix(best,texture(src,u).rgb,.38);}
 best+=(h2(gl_FragCoord.xy)-.5)*.014; o=vec4(best,1.);}`;
