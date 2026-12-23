// What every painted world shares: its two layers, how a narrow room recomposes, drift, water, mist and the painted light that breathes.
// A scene gives `scene(p)`; u is a place in the painting (0..1, y up). im0 is the back, im1 the foreground.
window.PAINTED = `
uniform sampler2D im0,im1;
vec3 back(vec2 u){return texture(im0,vec2(u.x,1.-u.y)).rgb;}
vec3 backLod(vec2 u,float l){return textureLod(im0,vec2(u.x,1.-u.y),l).rgb;}
vec4 fore(vec2 u){return texture(im1,vec2(u.x,1.-u.y));}
vec4 foreLod(vec2 u,float l){return textureLod(im1,vec2(u.x,1.-u.y),l);}
float lum(vec3 c){return dot(c,vec3(.3,.6,.1));}
float narrow(){return smoothstep(.76,.56,res.x/res.y);} // 0 in a full room, 1 in the narrowest
// The two layers' places for this pixel. A room at least as wide as it is tall shows the full width; a narrow one slides each
// layer to its own centre (bx, fx) and draws the foreground at size s, so the subject and the light both stay in view.
void rooms(vec2 p,float bx,float fx,float s,out vec2 u,out vec2 w){
  float as=res.x/res.y; u=(as>1.?p/as:p)+.5; w=u;
  if(as<1.){float n=narrow(),k=mix(1.,s,n); u.x=p.x+clamp(mix(.5,bx,n),as*.5,1.-as*.5);
    w=vec2(p.x/k+clamp(mix(.5,fx,n),as*.5/k,1.-as*.5/k),u.y/k);}
}
// Paint that drifts along v without ever running out: two copies half a turn apart, the one that has gone too far faded out.
vec3 drift(vec2 u,vec2 v,float rate){float a=fract(t*rate),b=fract(t*rate+.5);return mix(back(u-v*(a-.5)),back(u-v*(b-.5)),abs(a*2.-1.));}
// Where the ripples of water at depth z below its far shore move the reflection.
vec2 ripple(vec2 u,float z){float ir=1./(z+.05);
  return vec2((ns(vec2(u.x*ir*4.,ir*11.+t*.55))-.5)*.006+(ns(vec2(u.x*ir*13.-t*.2,ir*34.-t*.9))-.5)*.004,(ns(vec2(u.x*ir*13.-t*.2,ir*34.-t*.9))-.5)*.0045)*(.2+z*2.);}
// A bank of mist lying along y, thick th.
float bank(vec2 u,float y,float th,float f,float dr,float seed){return mist(vec2(u.x*1.5+seed,u.y*1.4),f,dr)*exp(-pow((u.y-y)/th,2.));}
`;
