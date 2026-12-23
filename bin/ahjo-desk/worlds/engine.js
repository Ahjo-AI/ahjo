// Draws a scene over its two painted layers at one moment. LAYERS holds the layers as data addresses: a page from disk may not read image files into WebGL.
window.WORLDS = window.WORLDS || {};
window.Engine = class {
  constructor(){
    this.c = document.createElement('canvas');
    const g = this.g = this.c.getContext('webgl2', {antialias:false, preserveDrawingBuffer:true, powerPreference:'low-power'});
    if (!g) throw new Error('This browser has no WebGL2');
    g.bindBuffer(g.ARRAY_BUFFER, g.createBuffer());
    g.bufferData(g.ARRAY_BUFFER, new Float32Array([-1,-1,3,-1,-1,3]), g.STATIC_DRAW);
    this.progs = {}; this.tex = g.createTexture(); this.fb = g.createFramebuffer();
  }
  prog(key, src){
    if (this.progs[key]) return this.progs[key];
    const g = this.g, p = g.createProgram();
    for (const [type, s] of [[g.VERTEX_SHADER, '#version 300 es\nin vec2 a;void main(){gl_Position=vec4(a,0,1);}'], [g.FRAGMENT_SHADER, src]]) {
      const sh = g.createShader(type); g.shaderSource(sh, s); g.compileShader(sh);
      if (!g.getShaderParameter(sh, g.COMPILE_STATUS)) throw new Error(key + ': ' + g.getShaderInfoLog(sh));
      g.attachShader(p, sh);
    }
    g.bindAttribLocation(p, 0, 'a'); g.linkProgram(p);
    if (!g.getProgramParameter(p, g.LINK_STATUS)) throw new Error(key + ': ' + g.getProgramInfoLog(p));
    const u = new Proxy({}, {get: (o, n) => n in o ? o[n] : (o[n] = g.getUniformLocation(p, n))});
    return this.progs[key] = {p, u};
  }
  size(w, h){
    if (this.c.width === w && this.c.height === h && this.sized) return;
    const g = this.g; this.c.width = w; this.c.height = h; this.sized = true;
    g.bindTexture(g.TEXTURE_2D, this.tex);
    g.texImage2D(g.TEXTURE_2D, 0, g.RGBA8, w, h, 0, g.RGBA, g.UNSIGNED_BYTE, null);
    for (const [k, v] of [[g.TEXTURE_MIN_FILTER, g.LINEAR],[g.TEXTURE_MAG_FILTER, g.LINEAR],[g.TEXTURE_WRAP_S, g.CLAMP_TO_EDGE],[g.TEXTURE_WRAP_T, g.CLAMP_TO_EDGE]]) g.texParameteri(g.TEXTURE_2D, k, v);
    g.bindFramebuffer(g.FRAMEBUFFER, this.fb);
    g.framebufferTexture2D(g.FRAMEBUFFER, g.COLOR_ATTACHMENT0, g.TEXTURE_2D, this.tex, 0);
  }
  // A world's painted layers, if it has any.
  async load(world){
    const g = this.g, W = WORLDS[world]; if (!W.images || W.tex) return;
    W.tex = await Promise.all(W.images.map(async src => { const i = new Image(); i.src = window.LAYERS?.[src] || src; await i.decode(); const x = g.createTexture();
      g.bindTexture(g.TEXTURE_2D, x); g.texImage2D(g.TEXTURE_2D, 0, g.RGBA8, g.RGBA, g.UNSIGNED_BYTE, i); g.generateMipmap(g.TEXTURE_2D);
      g.texParameteri(g.TEXTURE_2D, g.TEXTURE_MIN_FILTER, g.LINEAR_MIPMAP_LINEAR); g.texParameteri(g.TEXTURE_2D, g.TEXTURE_WRAP_S, g.CLAMP_TO_EDGE); g.texParameteri(g.TEXTURE_2D, g.TEXTURE_WRAP_T, g.CLAMP_TO_EDGE); return x; }));
  }
  draw(world, place, w, h, t, brush = 3){
    const g = this.g, W = WORLDS[world], P = W.fit && place === 'stage' ? W.fit(W.places[place], w / h) : W.places[place]; this.size(w, h);
    const s = this.prog(world, PARTS + W.scene + FRAME), b = this.prog('brush', BRUSH);
    g.viewport(0, 0, w, h); g.enableVertexAttribArray(0); g.vertexAttribPointer(0, 2, g.FLOAT, false, 0, 0);
    g.bindFramebuffer(g.FRAMEBUFFER, this.fb); g.useProgram(s.p);
    g.uniform2f(s.u.res, w, h); g.uniform1f(s.u.t, t); g.uniform3fv(s.u.cam, P.cam); g.uniform1f(s.u.px, P.cam[2] / h);
    g.uniform2fv(s.u.sun, P.sun); g.uniform4fv(s.u.subj, P.subj);
    (W.tex || []).forEach((x, i) => { g.activeTexture(g.TEXTURE1 + i); g.bindTexture(g.TEXTURE_2D, x); g.uniform1i(s.u['im' + i], 1 + i); }); g.activeTexture(g.TEXTURE0); g.drawArrays(g.TRIANGLES, 0, 3);
    g.bindFramebuffer(g.FRAMEBUFFER, null); g.useProgram(b.p); g.bindTexture(g.TEXTURE_2D, this.tex);
    g.uniform1i(b.u.src, 0); g.uniform2f(b.u.res, w, h); g.uniform1f(b.u.rad, brush); g.drawArrays(g.TRIANGLES, 0, 3);
    return this.c;
  }
};
