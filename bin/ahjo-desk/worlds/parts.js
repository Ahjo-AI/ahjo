// Noise, mist and stars for a scene, worked out from place and time alone.
// `sun` is the scene's own light in the sky, t the second, px one pixel's height; the view is 1 high with 0 in its middle.
window.PARTS = `#version 300 es
precision highp float;
uniform vec2 res,sun; uniform float t,px;
out vec4 o;
#define sat(x) clamp(x,0.,1.)
float h1(float n){return fract(sin(n*127.1)*43758.5453);}
float h2(vec2 p){p=fract(p*vec2(123.34,345.45));p+=dot(p,p+34.345);return fract(p.x*p.y);}
float ns(vec2 p){vec2 i=floor(p),f=fract(p);f=f*f*(3.-2.*f);
  return mix(mix(h2(i),h2(i+vec2(1,0)),f.x),mix(h2(i+vec2(0,1)),h2(i+vec2(1,1)),f.x),f.y);}
const mat2 R=mat2(.8,.6,-.6,.8);
float fbm(vec2 p){float a=.5,s=0.;for(int i=0;i<5;i++){s+=a*ns(p);p=R*p*2.03+7.1;a*=.5;}return s;}
float fbm3(vec2 p){float a=.5,s=0.;for(int i=0;i<3;i++){s+=a*ns(p);p=R*p*2.03+7.1;a*=.5;}return s/.875;}
float mist(vec2 p,float f,float drift){return smoothstep(.38,.86,fbm3(vec2(p.x*f-t*drift,p.y*f*3.6+t*drift*.3)));}
float stars(vec2 p,float cell){vec2 g=floor(p/cell),f=fract(p/cell)-.5;float r=h2(g+3.);vec2 c=(vec2(h2(g+9.),h2(g+21.))-.5)*.7;
  float tw=.65+.35*sin(t*(1.+3.*h2(g+5.))+r*40.);return step(.72,r)*tw*pow(sat(1.-length(f-c)*cell/(px*(.9+1.6*pow(h2(g+2.),6.)))),1.2)*(.35+.65*h2(g+8.));}
vec3 over(vec3 a,vec3 b,float k){return mix(a,b,sat(k));}
`;
// Every frame ends in a little grain, which keeps dark skies from banding.
window.FRAME = `
void main(){vec2 p=(gl_FragCoord.xy-.5*res)/res.y;o=vec4(max(scene(p),0.)+(h2(gl_FragCoord.xy)-.5)*.014,1.);}`;
