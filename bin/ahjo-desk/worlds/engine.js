// Draws scenes over their two painted layers, one moment at a time.
// LAYERS[scene] holds its [back, fore] as data addresses: a page from disk may not read image files into WebGL.
window.Engine = class {
  constructor() {
    this.c = document.createElement('canvas'); this.scenes = {};
    const g = this.g = this.c.getContext('webgl2', {antialias: false, preserveDrawingBuffer: true, powerPreference: 'low-power'});
    if (!g) throw new Error('This browser has no WebGL2');
    g.bindBuffer(g.ARRAY_BUFFER, g.createBuffer()); g.bufferData(g.ARRAY_BUFFER, new Float32Array([-1,-1,3,-1,-1,3]), g.STATIC_DRAW);
    g.enableVertexAttribArray(0); g.vertexAttribPointer(0, 2, g.FLOAT, false, 0, 0);
  }
  program(name, src) {
    const g = this.g, p = g.createProgram();
    for (const [type, s] of [[g.VERTEX_SHADER, '#version 300 es\nin vec2 a;void main(){gl_Position=vec4(a,0,1);}'], [g.FRAGMENT_SHADER, src]]) {
      const sh = g.createShader(type); g.shaderSource(sh, s); g.compileShader(sh);
      if (!g.getShaderParameter(sh, g.COMPILE_STATUS)) throw new Error(name + ': ' + g.getShaderInfoLog(sh));
      g.attachShader(p, sh);
    }
    g.bindAttribLocation(p, 0, 'a'); g.linkProgram(p);
    if (!g.getProgramParameter(p, g.LINK_STATUS)) throw new Error(name + ': ' + g.getProgramInfoLog(p));
    return p;
  }
  async load(name) {
    const g = this.g, W = WORLDS[name], p = this.program(name, PARTS + W.scene + FRAME);
    const tex = await Promise.all(LAYERS[name].map(async src => {
      const i = new Image(); i.src = src; await i.decode(); const x = g.createTexture(); g.bindTexture(g.TEXTURE_2D, x);
      g.texImage2D(g.TEXTURE_2D, 0, g.RGBA8, g.RGBA, g.UNSIGNED_BYTE, i); g.generateMipmap(g.TEXTURE_2D);
      g.texParameteri(g.TEXTURE_2D, g.TEXTURE_MIN_FILTER, g.LINEAR_MIPMAP_LINEAR);
      for (const k of [g.TEXTURE_WRAP_S, g.TEXTURE_WRAP_T]) g.texParameteri(g.TEXTURE_2D, k, g.CLAMP_TO_EDGE);
      return x;
    }));
    this.scenes[name] = {p, tex, sun: W.sun, at: n => g.getUniformLocation(p, n)};
  }
  draw(name, w, h, t) {
    const g = this.g, s = this.scenes[name];
    if (this.c.width !== w || this.c.height !== h) { this.c.width = w; this.c.height = h; }
    g.viewport(0, 0, w, h); g.useProgram(s.p);
    g.uniform2f(s.at('res'), w, h); g.uniform1f(s.at('t'), t); g.uniform1f(s.at('px'), 1 / h); g.uniform2fv(s.at('sun'), s.sun);
    s.tex.forEach((x, i) => { g.activeTexture(g.TEXTURE0 + i); g.bindTexture(g.TEXTURE_2D, x); g.uniform1i(s.at('im' + i), i); });
    g.drawArrays(g.TRIANGLES, 0, 3); return this.c;
  }
};
