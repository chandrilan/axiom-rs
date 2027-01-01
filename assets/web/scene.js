// The map as a scene in space (V-340): zones are plates, services pillars,
// requests points of light on arcs, the whole with a soft glow (V-441). Plain
// WebGL 2, no library. The labels are buttons of the page, so they can be read
// aloud and reached by keyboard.
'use strict';
const AXScene = (() => {
const sub = (a, b) => [a[0] - b[0], a[1] - b[1], a[2] - b[2]], dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
const cross = (a, b) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
const unit = a => { const l = Math.hypot(...a) || 1; return a.map(x => x / l) };
const mul = (a, b) => { const o = new Float32Array(16); for (let c = 0; c < 4; c++) for (let r = 0; r < 4; r++) { let t = 0; for (let k = 0; k < 4; k++) t += a[k * 4 + r] * b[c * 4 + k]; o[c * 4 + r] = t } return o };
const look = (eye, at) => { const z = unit(sub(eye, at)), x = unit(cross([0, 1, 0], z)), y = cross(z, x); return new Float32Array([x[0], y[0], z[0], 0, x[1], y[1], z[1], 0, x[2], y[2], z[2], 0, -dot(x, eye), -dot(y, eye), -dot(z, eye), 1]) };
const lens = (fov, aspect, near, far) => { const f = 1 / Math.tan(fov / 2); return new Float32Array([f / aspect, 0, 0, 0, 0, f, 0, 0, 0, 0, (far + near) / (near - far), -1, 0, 0, 2 * far * near / (near - far), 0]) };
const clamp = (v, a, b) => Math.max(a, Math.min(b, v));
const rgb = text => { const c = text.trim(); if (c[0] === '#') { const h = c.length < 6 ? [...c.slice(1, 4)].map(x => x + x).join('') : c.slice(1, 7); return [0, 2, 4].map(i => parseInt(h.slice(i, i + 2), 16) / 255) } const n = c.match(/[\d.]+/g) || [0, 0, 0]; return n.slice(0, 3).map(x => x / 255) };
const mix = (a, b, t) => a.map((x, i) => x + (b[i] - x) * t);

const LIGHT = `uniform vec3 uFog;uniform float uDim;uniform vec3 uEye;uniform float uFar;
vec3 lit(vec3 c,vec3 n,vec3 p){float sun=max(dot(n,normalize(vec3(-.45,.8,.5))),0.);float sky=.5+.5*n.y;vec3 o=c*(.42+.3*sky+.42*sun*(1.-uDim*.75));
float d=distance(p,uEye);return mix(mix(o,o*vec3(.45,.55,.8),uDim*.6),uFog,clamp((d-uFar*.9)/(uFar*1.6),0.,.75));}`;
const HEAD = '#version 300 es\nprecision highp float;\n';
const PILLAR = [HEAD + `layout(location=0)in vec4 aRing;layout(location=1)in vec2 aNorm;layout(location=2)in vec3 iPos;layout(location=3)in vec4 iSize;layout(location=4)in vec4 iColor;
uniform mat4 uView;out vec3 vP;out vec3 vN;out vec4 vC;out vec2 vF;
void main(){vec2 dir=vec2(cos(aRing.x),sin(aRing.x));float r=max(iSize.x-aRing.y,0.);float b=min(1.,iSize.y/.3);float y=aRing.w*iSize.y+aRing.z*b;
if(aRing.y>8.)r=0.;vP=iPos+vec3(dir.x*r,y,dir.y*r);vN=normalize(vec3(dir.x*aNorm.x,aNorm.y,dir.y*aNorm.x));vC=iColor;vF=vec2(y/max(iSize.y,.001),iSize.z);gl_Position=uView*vec4(vP,1.);}`,
HEAD + LIGHT + `in vec3 vP;in vec3 vN;in vec4 vC;in vec2 vF;uniform float uRim;out vec4 o;
void main(){vec3 N=normalize(vN);bool used=vF.x<=vF.y+.004||vF.y>=.999;vec3 c=used?vC.rgb:mix(vC.rgb,uFog,.62);c=lit(c,N,vP)*(1.+.12*uRim*(used?1.:0.));
float rim=pow(1.-abs(dot(N,normalize(uEye-vP))),2.2);c+=vC.rgb*rim*uRim*(used?1.:.7);
if(vF.y<.999)c+=mix(vC.rgb,vec3(1.),.4)*(1.-smoothstep(.0,.035,abs(vF.x-vF.y)));
o=vec4(c+vC.rgb*vC.a*(.25+.75*vF.x),1.);}`];
const PLATE = [HEAD + `layout(location=0)in vec3 aPos;layout(location=1)in vec3 aNorm;uniform mat4 uView;out vec3 vP;out vec3 vN;void main(){vP=aPos;vN=aNorm;gl_Position=uView*vec4(aPos,1.);}`,
HEAD + LIGHT + `in vec3 vP;in vec3 vN;uniform vec3 uColor;uniform float uAlpha;out vec4 o;void main(){vec2 g=abs(fract(vP.xz*.5)-.5);float line=vN.y>.9?1.-smoothstep(.0,.012,min(g.x,g.y)):0.;o=vec4(lit(uColor,normalize(vN),vP)*(1.+line*.06),uAlpha);}`];
const DISC = [HEAD + `layout(location=0)in vec2 aQuad;layout(location=2)in vec3 iPos;layout(location=3)in vec4 iSize;layout(location=4)in vec4 iColor;uniform mat4 uView;out vec2 vQ;out vec4 vC;out float vR;
void main(){vQ=aQuad;vC=iColor;vR=iSize.w;float r=(iSize.x+.34)*1.35;gl_Position=uView*vec4(iPos+vec3(aQuad.x*r,.012,aQuad.y*r),1.);}`,
HEAD + `in vec2 vQ;in vec4 vC;in float vR;uniform vec3 uShade;out vec4 o;void main(){float d=length(vQ)*1.35;if(d>1.35)discard;float w=fwidth(d);float ring=smoothstep(.86-w,.86,d)*(1.-smoothstep(1.-w,1.,d));float shade=(1.-smoothstep(.45,1.35,d))*.38;
float sel=vR*smoothstep(1.1-w,1.1,d)*(1.-smoothstep(1.2-w,1.2,d));vec4 c=vec4(uShade,shade);c=mix(c,vec4(vC.rgb,1.),ring);c=mix(c,vec4(vC.rgb,.8),sel);o=c;}`];
const WIRE = [HEAD + `layout(location=0)in vec3 aPos;layout(location=1)in vec3 aNext;layout(location=2)in vec2 aSide;layout(location=3)in vec4 aColor;uniform mat4 uView;uniform vec2 uSize;out vec4 vC;out float vS;
void main(){vec4 a=uView*vec4(aPos,1.),b=uView*vec4(aNext,1.);vec2 d=(b.xy/b.w-a.xy/a.w)*uSize;vec2 n=normalize(vec2(-d.y,d.x)+1e-6);a.xy+=n*aSide.x*aSide.y/uSize*a.w;vC=aColor;vS=aSide.x;gl_Position=a;}`,
HEAD + `in vec4 vC;in float vS;out vec4 o;void main(){float a=1.-smoothstep(.55,1.,abs(vS));o=vec4(vC.rgb,vC.a*a);}`];
const POINT = [HEAD + `layout(location=0)in vec4 aPos;layout(location=1)in vec4 aColor;uniform mat4 uView;uniform float uScale;out vec4 vC;void main(){gl_Position=uView*vec4(aPos.xyz,1.);gl_PointSize=clamp(aPos.w*uScale/gl_Position.w,2.,60.);vC=aColor;}`,
HEAD + `in vec4 vC;out vec4 o;void main(){float d=length(gl_PointCoord*2.-1.);float a=(1.-smoothstep(.34,.5,d))+.32*(1.-smoothstep(.3,1.,d));o=vec4(vC.rgb,vC.a*min(a,1.));}`];

// One triangle over the whole picture.
const FULL = HEAD + `out vec2 uv;void main(){uv=vec2(gl_VertexID<<1&2,gl_VertexID&2);gl_Position=vec4(uv*2.-1.,0.,1.);}`;
const BLUR = [FULL, HEAD + `in vec2 uv;uniform sampler2D t;uniform vec2 d;uniform float cut;out vec4 o;
void main(){float w[5]=float[](.227,.195,.122,.054,.016);vec3 s=vec3(0);for(int i=-4;i<=4;i++)s+=max(texture(t,uv+d*float(i)*1.6).rgb-cut,0.)*w[i<0?-i:i];o=vec4(s,1.);}`];
const GLOW = [FULL, HEAD + `in vec2 uv;uniform sampler2D a,b;uniform float edge;out vec4 o;void main(){vec3 c=texture(a,uv).rgb+texture(b,uv).rgb*1.05;vec2 q=uv-.5;o=vec4(c*(1.-dot(q,q)*edge),1.);}`];

const TIERS = { net: 2.7, proxy: 2.1, auth: 2.1, app: 1.4, db: .7, disk: 0, off: 0 };
const PITCH = [2.5, 2.15];

// `box` gets the canvas and the labels; `o` tells it what is chosen.
const create = (box, o) => {
  const canvas = document.createElement('canvas'), labels = document.createElement('div');
  canvas.className = 'gl'; canvas.tabIndex = 0; canvas.setAttribute('role', 'img'); canvas.setAttribute('aria-label', o.name); labels.className = 'labels';
  const gl = canvas.getContext('webgl2', { antialias: false, alpha: false, failIfMajorPerformanceCaveat: !o.force });
  if (!gl) return null;
  box.replaceChildren(canvas, labels);
  const program = ([v, f]) => {
    const p = gl.createProgram();
    for (const [k, src] of [[gl.VERTEX_SHADER, v], [gl.FRAGMENT_SHADER, f]]) { const s = gl.createShader(k); gl.shaderSource(s, src); gl.compileShader(s); if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(s)); gl.attachShader(p, s) }
    gl.linkProgram(p); if (!gl.getProgramParameter(p, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(p));
    const at = {}; return { p, at: n => at[n] ??= gl.getUniformLocation(p, n) };
  };
  const P = { pillar: program(PILLAR), plate: program(PLATE), disc: program(DISC), wire: program(WIRE), point: program(POINT), blur: program(BLUR), glow: program(GLOW) };
  const buffer = (data, use) => { const b = gl.createBuffer(); gl.bindBuffer(gl.ARRAY_BUFFER, b); if (data) gl.bufferData(gl.ARRAY_BUFFER, data, use || gl.STATIC_DRAW); return b };
  const attributes = (list, stride, each) => { let off = 0; for (const [at, n] of list) { gl.enableVertexAttribArray(at); gl.vertexAttribPointer(at, n, gl.FLOAT, false, stride * 4, off * 4); gl.vertexAttribDivisor(at, each ? 1 : 0); off += n } };

  // One pillar: rings of (angle, inset, height, at the top?) with a normal.
  const ring = [[0, 0, 0, 1, 0], [0, -.1, 1, 1, 0], [.03, -.03, 1, .7, .7], [.1, 0, 1, 0, 1], [9, 0, 1, 0, 1]], SEG = 36, tube = [];
  for (let r = 0; r < ring.length - 1; r++) for (let i = 0; i < SEG; i++) for (const [q, j] of [[r, i], [r + 1, i], [r, i + 1], [r, i + 1], [r + 1, i], [r + 1, i + 1]]) { const [a, y, t, nx, ny] = ring[q]; tube.push(j / SEG * Math.PI * 2, a, y, t, nx, ny) }
  const inst = buffer(), instanced = () => { gl.bindBuffer(gl.ARRAY_BUFFER, inst); attributes([[2, 3], [3, 4], [4, 4]], 11, true) };
  const vao = make => { const v = gl.createVertexArray(); gl.bindVertexArray(v); make(); gl.bindVertexArray(null); return v };
  const tubeB = buffer(new Float32Array(tube)), quadB = buffer(new Float32Array([-1, -1, 1, -1, -1, 1, -1, 1, 1, -1, 1, 1]));
  const vPillar = vao(() => { gl.bindBuffer(gl.ARRAY_BUFFER, tubeB); attributes([[0, 4], [1, 2]], 6); instanced() });
  const vDisc = vao(() => { gl.bindBuffer(gl.ARRAY_BUFFER, quadB); attributes([[0, 2]], 2); instanced() });
  const plateB = buffer(), wireB = buffer(), pointB = buffer();
  const vPlate = vao(() => { gl.bindBuffer(gl.ARRAY_BUFFER, plateB); attributes([[0, 3], [1, 3]], 6) });
  const vWire = vao(() => { gl.bindBuffer(gl.ARRAY_BUFFER, wireB); attributes([[0, 3], [1, 3], [2, 2], [3, 4]], 12) });
  const vPoint = vao(() => { gl.bindBuffer(gl.ARRAY_BUFFER, pointB); attributes([[0, 4], [1, 4]], 8) });

  // The picture is drawn aside with smooth edges, then shown with its glow.
  let aside = [];
  const target = (w, h, smooth) => {
    const tex = gl.createTexture(); gl.bindTexture(gl.TEXTURE_2D, tex); gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8, w, h);
    for (const [k, v] of [[gl.TEXTURE_MIN_FILTER, gl.LINEAR], [gl.TEXTURE_MAG_FILTER, gl.LINEAR], [gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE]]) gl.texParameteri(gl.TEXTURE_2D, k, v);
    const fb = gl.createFramebuffer(); gl.bindFramebuffer(gl.FRAMEBUFFER, fb); gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, tex, 0);
    const t = { fb, tex, w, h, ms: null, buffers: [] };
    if (smooth) {
      t.ms = gl.createFramebuffer(); gl.bindFramebuffer(gl.FRAMEBUFFER, t.ms); const samples = Math.min(4, gl.getParameter(gl.MAX_SAMPLES));
      for (const [format, where] of [[gl.RGBA8, gl.COLOR_ATTACHMENT0], [gl.DEPTH_COMPONENT24, gl.DEPTH_ATTACHMENT]]) { const r = gl.createRenderbuffer(); gl.bindRenderbuffer(gl.RENDERBUFFER, r); gl.renderbufferStorageMultisample(gl.RENDERBUFFER, samples, format, w, h); gl.framebufferRenderbuffer(gl.FRAMEBUFFER, where, gl.RENDERBUFFER, r); t.buffers.push(r) }
    }
    return t;
  };
  const targets = () => {
    for (const t of aside) { gl.deleteTexture(t.tex); gl.deleteFramebuffer(t.fb); gl.deleteFramebuffer(t.ms); for (const r of t.buffers) gl.deleteRenderbuffer(r) }
    const w = canvas.width, h = canvas.height, small = [Math.max(1, w >> 2), Math.max(1, h >> 2)];
    aside = [target(w, h, true), target(...small), target(...small)];
  };
  const glow = () => {
    const [picture, one, two] = aside;
    gl.disable(gl.DEPTH_TEST); gl.disable(gl.BLEND); gl.bindFramebuffer(gl.READ_FRAMEBUFFER, picture.ms); gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, picture.fb);
    gl.blitFramebuffer(0, 0, picture.w, picture.h, 0, 0, picture.w, picture.h, gl.COLOR_BUFFER_BIT, gl.NEAREST);
    gl.useProgram(P.blur.p); gl.viewport(0, 0, one.w, one.h);
    const pass = (from, to, x, y, cut) => { gl.bindFramebuffer(gl.FRAMEBUFFER, to.fb); gl.bindTexture(gl.TEXTURE_2D, from.tex); gl.uniform2f(P.blur.at('d'), x, y); gl.uniform1f(P.blur.at('cut'), cut); gl.drawArrays(gl.TRIANGLES, 0, 3) };
    // On a light page a glow would only wash the picture out.
    pass(picture, one, 1 / one.w, 0, light ? 1 : .55); pass(one, two, 0, 1 / one.h, 0); pass(two, one, 2 / one.w, 0, 0); pass(one, two, 0, 2 / one.h, 0);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null); gl.viewport(0, 0, canvas.width, canvas.height); gl.useProgram(P.glow.p); gl.uniform1i(P.glow.at('a'), 0); gl.uniform1i(P.glow.at('b'), 1); gl.uniform1f(P.glow.at('edge'), light ? 0 : .4);
    gl.activeTexture(gl.TEXTURE1); gl.bindTexture(gl.TEXTURE_2D, two.tex); gl.activeTexture(gl.TEXTURE0); gl.bindTexture(gl.TEXTURE_2D, picture.tex); gl.drawArrays(gl.TRIANGLES, 0, 3);
  };

  let narrow = false, edges = [], nodes = [], byId = new Map(), links = [], plates = 0, wires = 0, size = [12, 8], paint = null, C = {}, light = false, dots = [], queue = [], W = 1, H = 1, ratio = 1;
  const cam = { yaw: -.5, pitch: .72, dist: 30, at: [0, 1, 0] }, want = { ...cam, at: [...cam.at] }; let home = null, focus = null;
  // Once somebody moved the view it is theirs: a new size does not put it back.
  let own = false;
  const colors = () => {
    const css = getComputedStyle(document.documentElement), v = n => rgb(css.getPropertyValue(n));
    light = css.colorScheme === 'light';
    C = Object.fromEntries(['bg', 'deep', 'lift', 'foam', 'cell', 'step', 'needs', 'backup', 'traffic', 'gone', 'good', 'warn', 'bad', 'zone', 'line1', 'gone2'].map(n => [n, v('--' + n)]));
    C.mirror = C.needs; C.floor = light ? [.985, 1, .995] : mix(C.traffic, C.bg, .78); C.back = light ? mix(C.bg, C.lift, .35) : mix(C.bg, [0, 0, 0], .35);
    // Full screen on a phone is black around the model (V-476).
    if (document.fullscreenElement && matchMedia('(max-width:860px),(pointer:coarse)').matches) C.back = [0, 0, 0];
  };
  const tint = n => n.zone === 'db' ? C.needs : n.zone === 'disk' || n.zone === 'off' ? C.backup : n.zone === 'net' ? C.gone : n.zone === 'app' ? C.traffic : C.step;
  const vary = name => C[name.replace(/^var\(--|\)$/g, '')] || C.foam;

  // Where everything stands: plates from left to right, each a step lower.
  const layout = zones => {
    const mesh = []; let x = 0; edges = [];
    narrow = W < 600;
    // A strip of the plate is kept for its title.
    const [step, per, strip] = narrow ? [2.75, () => 3, 1.5] : [3.3, () => 14, 1.5];
    const wall = (x0, x1, z0, z1, y, tone) => {
      const r = .55, n = 7, edge = [];
      for (const [cx, cz, a] of [[x1 - r, z1 - r, 0], [x0 + r, z1 - r, 1], [x0 + r, z0 + r, 2], [x1 - r, z0 + r, 3]]) for (let i = 0; i <= n; i++) { const w = (a + i / n) * Math.PI / 2; edge.push([cx + Math.cos(w) * r, cz + Math.sin(w) * r, Math.cos(w), Math.sin(w)]) }
      const mx = (x0 + x1) / 2, mz = (z0 + z1) / 2, low = y - .42;
      edge.forEach((a, i) => { const b = edge[(i + 1) % edge.length]; edges.push([[a[0], y + .01, a[1]], [b[0], y + .01, b[1]], tone]); mesh.push(mx, y, mz, 0, 1, 0, a[0], y, a[1], 0, 1, 0, b[0], y, b[1], 0, 1, 0); for (const [p, h] of [[a, y], [a, low], [b, y], [b, y], [a, low], [b, low]]) mesh.push(p[0], h, p[1], p[2], 0, p[3]) });
    };
    nodes = []; const heads = [], total = zones.map(([z, , all]) => { const l = all.filter(n => !n.of), cols = Math.max(1, Math.ceil(l.length / per(z))); return [cols, Math.ceil(l.length / cols), narrow && l.length < all.length ? 1.3 : 0] });
    const before = narrow ? strip : 0, back = narrow ? 0 : strip, apartOf = extra => extra ? step * 1.6 : step;
    // A wide screen: one row of names for every plate, with room between.
    const column = narrow ? PITCH[0] : 5.6, span = ([c, , m]) => (c + m) * column + before + .5, depth = ([, rows, extra]) => Math.max((rows - 1) * apartOf(extra) + step + .5, 3);
    // Services and databases carry the most names: more room between them.
    const room = narrow ? 0 : 3.4, wide = total.reduce((t, c) => t + span(c) + 1.5, -1.5) + room, deep = Math.max(...total.map(depth));
    zones.forEach(([z, title, list], k) => {
      const [cols, rows, extra] = total[k], w = span(total[k]), apart = apartOf(extra), d = depth(total[k]), left = x - wide / 2, x0 = left + before, y = TIERS[z] ?? 0, mid = 0;
      wall(left, left + w, mid - d / 2, mid + d / 2 + back, y);
      // The title lies on its plate, on the side one looks from.
      heads.push({ title, p: narrow ? [left + .6, y, mid] : [left + w / 2, y, mid + d / 2 + back - .45] });
      const own = list.filter(n => !n.of), add = (n, p, r) => nodes.push({ n, id: n.id, zone: z, p, r, h: 1, glow: 0, flash: C.foam, open: 0, off: 0 });
      own.forEach((n, i) => {
        const c = Math.floor(i / rows), r = i % rows, here = Math.min(rows, own.length - c * rows), // Every second plate stands half a row lower, so that names pass each other.
        at = [x0 + .25 + (c + .5 + extra / 2) * column, y, mid + (r - (here - 1) / 2) * apart + (narrow || here < 4 ? 0 : (k % 2 - .5) * apart * .5)];
        add(n, at, n.mirror ? .34 : z === 'disk' ? .85 : narrow ? .56 : .72);
        // Upright, neighbours in a row are named one line apart.
        nodes.at(-1).lift = narrow ? r % 2 * 1.05 : 0;
        // A mirror is its two disks, side by side on a step of their own
        // around the place of the volume, which itself is only their name.
        const twins = list.filter(m => m.of === n.id);
        if (!twins.length) return;
        // One frame around both, its title says how the two stand.
        const frame = n.frame || {};
        nodes.at(-1).r = .05; nodes.at(-1).volume = true;
        const gap = 2.6, first = at[0] - (twins.length - 1) / 2 * gap;
        wall(first - 1, first + (twins.length - 1) * gap + 1, at[2] - 1, at[2] + 1, y + .15, frame.tone === 'good' ? undefined : frame.tone);
        heads.push({ title: frame.say || '', tone: frame.tone, pick: n.id, p: narrow ? [first - 1, y + .15, at[2]] : [at[0], y + .15, at[2] + 1.15] });
        twins.forEach((m, j) => { add(m, [first + j * gap, y + .15, at[2]], .66); nodes.at(-1).lift = narrow ? 0 : j % 2 * 1.1 });
      });
      x += w + 1.5 + (z === 'app' ? room : 0);
    });
    byId = new Map(nodes.map(n => [n.id, n])); size = [wide, deep];
    // Upright the map is as long as it needs to be, and the page scrolls through it.
    box.style.height = narrow && !document.fullscreenElement ? Math.round(wide / (deep + 1.5) * box.clientWidth * .9) + 'px' : '';
    gl.bindBuffer(gl.ARRAY_BUFFER, plateB); gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(mesh), gl.STATIC_DRAW); plates = mesh.length / 6;
    return heads;
  };
  const curve = (a, b) => {
    const A = byId.get(a), B = byId.get(b); if (!A || !B) return null;
    const p = [A.p[0], A.p[1] + A.h * .82, A.p[2]], q = [B.p[0], B.p[1] + B.h * .82, B.p[2]], up = Math.max(p[1], q[1]) + .7 + Math.hypot(p[0] - q[0], p[2] - q[2]) * .17;
    return t => { const u = 1 - t, f = (x, m, y) => u * u * u * x + 3 * u * t * (u * m[0] + t * m[1]) + t * t * t * y; return [f(p[0], [p[0] * .78 + q[0] * .22, p[0] * .22 + q[0] * .78], q[0]), f(p[1], [up, up], q[1]), f(p[2], [p[2], q[2]], q[2])] };
  };
  const bar = (a, b) => {
    const A = byId.get(a), B = byId.get(b); if (!A || !B) return null;
    const p = [A.p[0], A.p[1] + A.h * .7, A.p[2]], q = [B.p[0], B.p[1] + B.h * .7, B.p[2]];
    return t => p.map((x, k) => x + (q[k] - x) * t);
  };
  const wiring = () => {
    const out = [], N = 26;
    for (const l of links) {
      // The two disks of a mirror: not an arc but a solid double bar.
      const bond = l.kind === 'mirror', f = bond ? bar(l.a, l.b) : curve(l.a, l.b); if (!f) continue;
      const c = [...(l.dead ? C.gone2 : C[l.kind] || C.foam), l.off ? .06 : bond ? 1 : l.hot ? .95 : light ? .65 : .58], w = bond ? 7 : (l.hot ? 2.8 : 1.8) + Math.min(4, l.w || 0);
      for (const shift of bond ? [-.2, .2] : [0]) {
        const row = [], at = t => { const p = f(t); return [p[0], p[1], p[2] + shift] };
        for (let i = 0; i <= N; i++) { const p = at(i / N), q = i < N ? at((i + 1) / N) : at(1).map((x, k) => x + (x - at(1 - 1 / N)[k])); row.push([p, q]) }
        for (let i = 0; i < N; i++) { const v = (k, s) => out.push(...row[k][0], ...row[k][1], s, w, ...c); v(i, -1); v(i, 1); v(i + 1, -1); v(i + 1, -1); v(i, 1); v(i + 1, 1) }
      }
    }
    const rim = [...C.traffic, light ? .35 : .4];
    for (const [p, q, tone] of edges) {
      const framed = tone ? [...C[tone], .95] : rim, on = q.map((x, k) => x + (x - p[k])), v = (at, next, side) => out.push(...at, ...next, side, tone ? 3 : 1.6, ...framed);
      v(p, q, -1); v(p, q, 1); v(q, on, -1); v(q, on, -1); v(p, q, 1); v(q, on, 1);
    }
    gl.bindBuffer(gl.ARRAY_BUFFER, wireB); gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(out), gl.DYNAMIC_DRAW); wires = out.length / 12;
  };
  let heads = [], marks = [];
  const el = (tag, cls, ...kids) => { const e = document.createElement(tag); e.className = cls; e.append(...kids); return e };
  const set = (zones, wiresOf, view) => {
    paint = view; colors();
    const before = new Map(nodes.map(n => [n.id, n])), active = document.activeElement?.dataset?.n, shape = (box.clientWidth < 600) + zones.map(z => z[2].map(n => n.id).join()).join('|');
    const tops = layout(zones), most = Math.max(1, ...nodes.map(n => n.n.load || 0));
    for (const n of nodes) {
      n.h = n.n.mirror ? .02 : n.n.of ? 1.3 : n.zone === 'disk' ? 1.9 : n.zone === 'net' ? .5 : n.zone === 'off' ? 1.2 : .55 + 2.3 * Math.sqrt((n.n.load || 0) / most);
      n.fill = n.n.disk?.all ? n.n.disk.used / n.n.disk.all : 1; const old = before.get(n.id); if (old) { n.open = old.open; n.glow = old.glow; n.flash = old.flash }
    }
    links = wiresOf;
    if (set.shape !== shape) {
      set.shape = shape; labels.replaceChildren();
      if (!home) { fit(); Object.assign(cam, want, { at: [...want.at] }) } else fit(own);
    }
    // The titles are made anew each time: that of a mirror changes.
    const focused = active;
    heads.forEach(x => x.e.remove());
    heads = tops.map(t => { const e = el(t.pick ? 'button' : 'span', t.pick ? 'head frame ' + (t.tone || 'good') : 'head', t.title); if (t.pick) { e.dataset.n = t.pick; e.addEventListener('click', () => o.pick(t.pick)) } labels.append(e); return { ...t, e } });
    labels.querySelectorAll('.mark').forEach(e => e.remove());
    marks = nodes.map(n => { const e = o.label(n.n); e.className = 'mark node gone'; labels.append(e); return { n, e, show: null } });
    if (active) labels.querySelector(`[data-n="${CSS.escape(active)}"]`)?.focus({ preventScroll: true });
    restyle(); wake();
  };
  const restyle = () => { if (!paint) return; colors(); for (const l of links) Object.assign(l, paint.link(l)); wiring(); wake() };

  // ---- the camera
  // Turned so that everything fits with room for the labels.
  const fit = keep => {
    // The plates have to be seen whole; the services need room for their names as well.
    const rims = edges.map(e => e[0]);
    const tall = W / H < 1.1, c = { yaw: tall ? -1.5708 : -.06, pitch: tall ? 1.12 : 1.14, dist: 30, at: [0, 1, 0] }, body = nodes.flatMap(n => [-1, 1].flatMap(k => [[n.p[0] + k, n.p[1], n.p[2] + k], [n.p[0] - k, n.p[1] + n.h, n.p[2] + k]]));
    const sx = 1 - Math.min(.3, (narrow ? 40 : 90) / W), sy = 1 - Math.min(.3, 70 / H), f = 1 / Math.tan(.3);
    for (let k = 0; k < 14 && body.length; k++) {
      const back = [Math.sin(c.yaw) * Math.cos(c.pitch), Math.sin(c.pitch), Math.cos(c.yaw) * Math.cos(c.pitch)], right = unit(cross([0, 1, 0], back)), up = cross(back, right);
      const on = list => list.map(p => { const d = sub(p, c.at), z = c.dist - dot(d, back); return [dot(d, right) / z * f / (W / H), dot(d, up) / z * f] }), seen = on(body), all = [...seen, ...on(rims)], low = (i, of = all) => Math.min(...of.map(p => p[i])), high = (i, of = all) => Math.max(...of.map(p => p[i]));
      const mx = (low(0) + high(0)) / 2 * c.dist / f * (W / H), my = (low(1) + high(1)) / 2 * c.dist / f;
      c.at = c.at.map((v, i) => v + right[i] * mx + up[i] * my); c.dist *= Math.max((high(0, seen) - low(0, seen)) / 2 / sx, (high(1, seen) - low(1, seen)) / 2 / sy, (high(0) - low(0)) / 2 / (1 - 24 / W), (high(1) - low(1)) / 2 / .98);
    }
    home = c; if (!keep) { Object.assign(want, home, { at: [...home.at] }); focus = null }
  };
  const fly = id => { const n = byId.get(id); if (!n) return; focus = id; own = true; want.at = [n.p[0], n.p[1] + .6, n.p[2]]; want.dist = 9.5; want.pitch = .62; wake() };
  const near = () => clamp((15 - cam.dist) / 4, 0, 1);
  const move = (dx, dy) => { own = true; const k = want.dist * 2 * Math.tan(.3) / H, c = Math.cos(want.yaw), s = Math.sin(want.yaw), t = Math.max(.25, Math.abs(Math.sin(want.pitch + .15))); const far = size[0] + size[1]; want.at[0] = clamp(want.at[0] - (dx * c + dy * s / t) * k, -far, far); want.at[2] = clamp(want.at[2] - (-dx * s + dy * c / t) * k, -far, far); wake() };
  const turn = (dx, dy) => { own = true; want.yaw -= dx * .006; want.pitch = clamp(want.pitch + dy * .005, -1.5, 1.5); wake() };
  // Nearer than the closest distance, the eye flies on through the map.
  const zoom = f => {
    own = true; let d = want.dist * f;
    if (d < 4) { const on = 4 - d; d = 4; const far = size[0] + size[1]; want.at[0] = clamp(want.at[0] - Math.sin(want.yaw) * on, -far, far); want.at[2] = clamp(want.at[2] - Math.cos(want.yaw) * on, -far, far); want.at[1] = clamp(want.at[1] - Math.sin(want.pitch) * on, -4, 8) }
    want.dist = Math.min(d, (home?.dist || 30) * 4); wake();
  };
  // A walk with W, A, S, D, down and up with Q and E.
  const walk = (ahead, aside_, up) => { own = true; const s = want.dist * .06, far = size[0] + size[1]; want.at[0] = clamp(want.at[0] + (-Math.sin(want.yaw) * ahead + Math.cos(want.yaw) * aside_) * s, -far, far); want.at[2] = clamp(want.at[2] + (-Math.cos(want.yaw) * ahead - Math.sin(want.yaw) * aside_) * s, -far, far); want.at[1] = clamp(want.at[1] + up * s, -4, 8); wake() };
  // Zooms towards a point of the picture, so that the edges can be reached.
  const toward = (f, [x, y]) => { const was = want.dist; zoom(f); const k = 1 - want.dist / was; move((W / 2 - x) * k, (H / 2 - y) * k) };
  let view = null, eye = [0, 0, 0];
  const project = p => { const m = view, w = m[3] * p[0] + m[7] * p[1] + m[11] * p[2] + m[15]; if (w <= .1) return null; return [((m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12]) / w * .5 + .5) * W, (.5 - (m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13]) / w * .5) * H, w] };
  const pick = (x, y) => { let best = null, far = 1e9; for (const n of nodes) { const a = project(n.p), b = project([n.p[0], n.p[1] + n.h, n.p[2]]); if (!a || !b) continue; const r = Math.max(14, n.r / a[2] * H / (2 * Math.tan(.3))), dx = b[0] - a[0], dy = b[1] - a[1], t = clamp(((x - a[0]) * dx + (y - a[1]) * dy) / (dx * dx + dy * dy || 1), 0, 1); if (Math.hypot(x - a[0] - dx * t, y - a[1] - dy * t) < r && a[2] < far) { far = a[2]; best = n.id } } return best };

  // The box outlives the scene: what listens to it ends with the scene.
  const ended = new AbortController();
  const fingers = new Map(); let moved = 0, span = 0, armed = false;
  const place = e => { const r = canvas.getBoundingClientRect(); return [e.clientX - r.left, e.clientY - r.top] };
  // The names lie over the map: a drag may begin on one of them. Until it is a
  // drag the pointer stays with the name, or its click would be lost.
  const listen = (kind, what) => box.addEventListener(kind, what, { signal: ended.signal });
  const hold = id => { if (!canvas.hasPointerCapture(id)) try { canvas.setPointerCapture(id) } catch { /* the finger is gone */ } };
  listen('pointerdown', e => { fingers.set(e.pointerId, place(e)); moved = 0; span = 0; armed = true; if (e.target === canvas) hold(e.pointerId) });
  listen('pointermove', e => {
    const was = fingers.get(e.pointerId), now = place(e);
    if (!was) { if (e.target === canvas) canvas.style.cursor = pick(...now) ? 'pointer' : 'grab'; return }
    const dx = now[0] - was[0], dy = now[1] - was[1]; moved += Math.abs(dx) + Math.abs(dy); fingers.set(e.pointerId, now);
    if (moved < 6 && fingers.size === 1 && e.target !== canvas) return;
    hold(e.pointerId);
    if (fingers.size === 2) { const [a, b] = [...fingers.values()], d = Math.hypot(a[0] - b[0], a[1] - b[1]); if (span) toward(span / d, [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2]); span = d; move(dx / 2, dy / 2) }
    else if (e.buttons & 6 || e.shiftKey) move(dx, dy); // Up and down with one finger belongs to the page, except in full screen.
    else turn(dx, e.pointerType === 'touch' && !document.fullscreenElement ? 0 : dy);
  });
  const up = e => { if (e.type === 'pointerup' && fingers.size === 1 && moved < 6 && e.target === canvas) { const id = pick(...place(e)); if (id) o.pick(id) } fingers.delete(e.pointerId); span = 0 };
  listen('pointerup', up); listen('pointercancel', up); listen('contextmenu', e => e.preventDefault());
  // The end of a drag is no click on the name it began on.
  box.addEventListener('click', e => { if (moved >= 6 && e.detail) e.stopPropagation() }, { capture: true, signal: ended.signal });
  canvas.addEventListener('dblclick', e => { const id = pick(...place(e)); if (id) fly(id); else reset() });
  // The wheel belongs to the page until somebody clicked into the scene.
  box.addEventListener('wheel', e => { if (!armed && !e.ctrlKey && !document.fullscreenElement) return; e.preventDefault(); toward(Math.exp(clamp(e.deltaY, -120, 120) * .0022), place(e)) }, { passive: false, signal: ended.signal });
  box.addEventListener('pointerleave', e => { if (e.pointerType === 'mouse') armed = false }, { signal: ended.signal });
  canvas.addEventListener('keydown', e => { if (e.ctrlKey || e.metaKey || e.altKey) return; const k = { ArrowLeft: () => turn(-24, 0), ArrowRight: () => turn(24, 0), ArrowUp: () => turn(0, 24), ArrowDown: () => turn(0, -24), '+': () => zoom(.85), '-': () => zoom(1.18), Home: () => reset(), w: () => walk(1, 0, 0), s: () => walk(-1, 0, 0), a: () => walk(0, -1, 0), d: () => walk(0, 1, 0), q: () => walk(0, 0, -1), e: () => walk(0, 0, 1) }[e.key]; if (k) { e.preventDefault(); k() } });
  const reset = () => { own = false; fit(); wake() };

  // ---- requests and other travellers
  const send = (path, color, at, kind) => { if (queue.length >= 4000) queue = queue.filter(q => q.at > performance.now()); if (queue.length < 4000) queue.push({ path, color, at, kind }) };
  const depart = now => {
    let rest = null;
    // What was due while nobody saw the map does not come all at once.
    for (const q of queue) if (q.at <= now) { if (dots.length < 900 && now - q.at < 2000) dots.push({ ...q, leg: 0, t: 0, v: q.kind ? .5 : .8 + Math.random() * .25, side: (Math.random() - .5) * .22 }) } else (rest ??= []).push(q);
    queue = rest || [];
  };
  const travel = (dt, out) => {
    const known = new Map(), way = (a, b) => { const k = a + '|' + b; if (!known.has(k)) known.set(k, curve(a, b)); return known.get(k) };
    dots = dots.filter(d => {
      d.t += dt * d.v; const [a, b] = [d.path[d.leg], d.path[d.leg + 1]];
      if (d.t >= 1) { const n = byId.get(b); if (d.leg + 2 >= d.path.length) { if (n) { n.glow = 1; n.flash = vary(d.color) } return false } d.leg++; d.t = 0; return true }
      const f = way(a, b); if (!f) return false; const c = vary(d.color);
      for (let i = 0; i < 12; i++) { const t = d.t - i * .016; if (t < 0) break; const p = f(t); out.push(p[0] + d.side, p[1], p[2] + d.side, (d.kind ? .22 : .32) * (1 - i * .07), ...c, (1 - i / 12) * .95) }
      return true;
    });
  };

  // ---- a picture
  let awake = false, visible = true, last = 0, slow = 0, frames = 0, still = 0, dead = false, next = 0;
  const wake = () => { still = 0; if (!awake && visible && !dead) { awake = true; last = performance.now(); requestAnimationFrame(frame) } };
  const uniforms = p => { gl.useProgram(p.p); gl.uniformMatrix4fv(p.at('uView'), false, view); gl.uniform3fv(p.at('uFog'), C.back); gl.uniform1f(p.at('uDim'), 0); gl.uniform3fv(p.at('uEye'), eye); gl.uniform1f(p.at('uFar'), Math.max(home?.dist || 30, cam.dist)) };
  const frame = now => {
    awake = false; if (dead || !visible || !paint) return;
    const gap = Math.max(0, now - last), dt = Math.min(.06, gap / 1000); last = now;
    // A device that cannot follow gets fewer pixels, then the flat map.
    if (gap < 500 && ++frames > 20) { slow += gap > 70 ? 1 : slow > 0 ? -1 : 0; if (slow > 50) { slow = 0; frames = 0; if (ratio > 1) { ratio = 1; resize() } else if (!o.force) { stop(); o.weak(); return } } }
    const ease = 1 - Math.exp(-dt * 7); let moving = dots.length;
    for (const k of ['yaw', 'pitch', 'dist']) { const d = want[k] - cam[k]; cam[k] += d * (o.calm ? 1 : ease); if (Math.abs(d) > .002) moving = 1 }
    for (let i = 0; i < 3; i++) { const d = want.at[i] - cam.at[i]; cam.at[i] += d * (o.calm ? 1 : ease); if (Math.abs(d) > .002) moving = 1 }
    eye = [cam.at[0] + Math.sin(cam.yaw) * Math.cos(cam.pitch) * cam.dist, cam.at[1] + Math.sin(cam.pitch) * cam.dist, cam.at[2] + Math.cos(cam.yaw) * Math.cos(cam.pitch) * cam.dist];
    view = mul(lens(.6, W / H, .3, 900), look(eye, cam.at));
    const points = []; depart(now); travel(dt, points);
    // The service closest to what is looked at opens when one comes near.
    const zoomed = near(), mid = zoomed ? nodes.filter(n => n.n.containers?.length > 1).map(n => [Math.hypot(n.p[0] - cam.at[0], n.p[2] - cam.at[2]), n]).sort((a, b) => a[0] - b[0])[0] : null, inner = [];
    const all = [];
    for (const n of nodes) {
      const st = paint.node(n.n), open = mid && mid[1] === n && mid[0] < 1.6 ? zoomed : 0;
      n.open += (open - n.open) * (o.calm ? 1 : ease); if (Math.abs(open - n.open) > .004) moving = 1;
      if (n.glow > .01) { n.glow *= Math.exp(-dt * 2.6); moving = 1 } else n.glow = 0;
      const down = st.away ? 1 : 0; n.low ??= down; n.low += (down - n.low) * (o.calm ? 1 : ease * .5); if (Math.abs(down - n.low) > .004) moving = 1;
      // What is away sinks into the floor, and rises when it is back.
      const e = n.open, tall = n.h + (.12 - n.h) * n.low, h = tall + (.22 - tall) * e, r = n.r + (1.12 - n.r) * e, base = st.away || st.down ? mix(C.gone2, C.back, .45) : mix(tint(n), C.back, st.off ? .72 : light ? .12 : .06), c = n.glow ? mix(base, n.flash, n.glow * .7) : base;
      n.top = n.p[1] + h; n.off = st.off;
      all.push(...n.p, r, h, n.fill, st.selected ? 1 : 0, ...c, n.glow * .35 + (st.selected ? .1 : 0), ...vary(st.color));
      if (e > .15) { const l = n.n.containers, R = l.length < 2 ? 0 : .74, cr = Math.min(.24, R ? Math.sin(Math.PI / l.length) * R * .82 : .3); l.forEach((x, i) => { const w = i / l.length * Math.PI * 2 + .4, p = [n.p[0] + Math.cos(w) * R, n.top, n.p[2] + Math.sin(w) * R], ch = (.35 + (x.store ? .25 : .5)) * e; inner.push({ x, p: [p[0], p[1] + ch, p[2]] }); all.push(...p, cr, ch, 1, 0, ...(x.state === 'up' ? mix(x.store ? C.needs : C.traffic, C.foam, .25) : C.gone2), .05, ...vary(paint.state(x.state))) }) }
    }
    const count = all.length / 14, pill = new Float32Array(count * 11), disc = new Float32Array(nodes.length * 11); let k = 0;
    for (let i = 0; i < count; i++) { for (let j = 0; j < 11; j++) pill[i * 11 + j] = all[i * 14 + j]; const isNode = all[i * 14 + 3] > .3; if (isNode && k < nodes.length) { disc.set(pill.subarray(i * 11, i * 11 + 7), k * 11); disc.set(all.slice(i * 14 + 11, i * 14 + 14), k * 11 + 7); disc[k * 11 + 10] = 1; k++ } }
    gl.bindFramebuffer(gl.FRAMEBUFFER, aside[0].ms); gl.viewport(0, 0, canvas.width, canvas.height); gl.clearColor(...C.back, 1); gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT); gl.enable(gl.DEPTH_TEST); gl.disable(gl.BLEND);
    uniforms(P.plate); gl.uniform3fv(P.plate.at('uColor'), C.floor); gl.bindVertexArray(vPlate);
    // Glass: from below one looks through it.
    const under = eye[1] < 0; gl.uniform1f(P.plate.at('uAlpha'), under ? .2 : light ? 1 : .55); gl.enable(gl.BLEND); gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA); gl.depthMask(!under); gl.drawArrays(gl.TRIANGLES, 0, plates); gl.depthMask(true);
    gl.enable(gl.BLEND); gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA); gl.depthMask(false);
    uniforms(P.disc); gl.uniform3fv(P.disc.at('uShade'), light ? [.1, .25, .25] : [0, .03, .04]); gl.bindVertexArray(vDisc); gl.bindBuffer(gl.ARRAY_BUFFER, inst); gl.bufferData(gl.ARRAY_BUFFER, disc, gl.DYNAMIC_DRAW); gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, k);
    gl.depthMask(true); gl.disable(gl.BLEND);
    uniforms(P.pillar); gl.uniform1f(P.pillar.at('uRim'), light ? .1 : .7); gl.bindVertexArray(vPillar); gl.bindBuffer(gl.ARRAY_BUFFER, inst); gl.bufferData(gl.ARRAY_BUFFER, pill, gl.DYNAMIC_DRAW); gl.drawArraysInstanced(gl.TRIANGLES, 0, tube.length / 6, count);
    gl.enable(gl.BLEND); gl.depthMask(false);
    if (wires) { uniforms(P.wire); gl.uniform2f(P.wire.at('uSize'), W, H); gl.bindVertexArray(vWire); gl.drawArrays(gl.TRIANGLES, 0, wires) }
    if (points.length) { if (!light) gl.blendFunc(gl.SRC_ALPHA, gl.ONE); uniforms(P.point); gl.uniform1f(P.point.at('uScale'), canvas.height / .62); gl.bindVertexArray(vPoint); gl.bindBuffer(gl.ARRAY_BUFFER, pointB); gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(points), gl.DYNAMIC_DRAW); gl.drawArrays(gl.POINTS, 0, points.length / 8); gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA) }
    gl.depthMask(true); gl.bindVertexArray(null);
    glow();
    name(inner);
    if (moving) still = 0;
    // Nothing moves: the next picture only when something happens. A new size
    // may have asked for one already; two at a time would never end.
    if (still++ < 4) { if (!awake) { awake = true; requestAnimationFrame(frame) } }
    else if (queue.length) { clearTimeout(next); next = setTimeout(wake, clamp(queue.reduce((t, q) => Math.min(t, q.at), Infinity) - now, 20, 1000)) }
  };
  // Labels that would cover a more important one step back.
  let parts = [];
  const name = inner => {
    if (labels.classList.contains('narrow') !== narrow) { labels.classList.toggle('narrow', narrow); for (const m of marks) m.w = m.t = undefined }
    const taken = [], free = (x, y, w, h) => { const r = [x - w / 2, y, x + w / 2, y + h]; if (taken.some(t => r[0] < t[2] && r[2] > t[0] && r[1] < t[3] && r[3] > t[1])) return false; taken.push(r); return true };
    for (const x of heads) { const p = project(x.p); if (p) { x.w ||= x.e.offsetWidth; taken.push([p[0] - x.w / 2, p[1] - 11, p[0] + x.w / 2, p[1] + 11]) } }
    const list = marks.map(m => { const st = paint.node(m.n.n), p = project([m.n.p[0], m.n.top + .12, m.n.p[2]]); return { m, st, p, rank: (st.selected ? 1e6 : 0) + (st.down ? 1e5 : 0) + (m.n.open > .3 ? 1e7 : 0) + (m.n.zone === 'disk' ? 500 : m.n.zone === 'app' ? 200 : 300) - (p ? p[2] : 1e3) } }).sort((a, b) => b.rank - a.rank);
    for (const { m, st, p } of list) {
      m.w ??= m.e.offsetWidth || 90; m.t ??= m.e.offsetHeight || 38;
      const inside = !m.n.volume && p && p[0] > -40 && p[0] < W + 40 && p[1] > -20 && p[1] < H + 40, y = p ? p[1] - m.t * (1 + (m.n.lift || 0)) - 6 : 0, ok = inside && free(p[0], y, m.w * .94, m.t * .9);
      if (p) m.e.style.transform = `translate(${(p[0] - m.w / 2).toFixed(1)}px,${y.toFixed(1)}px)`;
      const how = 'mark node' + (ok ? '' : inside ? ' back' : ' gone') + (st.off ? ' off' : '') + (st.down ? ' down' : ''); if (m.e.className !== how) m.e.className = how;
      if (m.pressed !== st.selected) { m.pressed = st.selected; m.e.setAttribute('aria-pressed', String(!!st.selected)) }
      if (m.color !== st.color) { m.color = st.color; m.e.style.setProperty('--s', st.color) }
    }
    for (const x of heads) { const p = project(x.p); if (p) x.e.style.transform = `translate(${p[0].toFixed(1)}px,${p[1].toFixed(1)}px) translate(-50%,-50%)`; x.e.hidden = !p || near() > .6 }
    if (parts.length !== inner.length || parts.some((q, i) => q.id !== inner[i].x.name)) { parts.forEach(q => q.e.remove()); parts = inner.map(i => { const e = el('span', 'part', i.x.name); labels.append(e); return { id: i.x.name, e } }) }
    inner.forEach((i, n) => { const p = project(i.p), e = parts[n].e; if (p) { const w = i.x.name.length * 7 + 12; e.style.transform = `translate(-50%,-100%) translate(${p[0].toFixed(1)}px,${(p[1] - 4).toFixed(1)}px)`; e.classList.toggle('back', !free(p[0], p[1] - 24, w, 20)) } });
  };
  const resize = () => { const w = box.clientWidth, h = box.clientHeight; if (!w || !h) return; const turned = paint && (w < 600) !== narrow; W = w; H = h; canvas.width = Math.round(w * ratio); canvas.height = Math.round(h * ratio); targets(); fit(own); if (turned) o.redraw(); wake() };
  const stop = () => { dead = true; clearTimeout(next); ended.abort(); box.style.height = ''; ro.disconnect(); io.disconnect(); gl.getExtension('WEBGL_lose_context')?.loseContext(); box.replaceChildren() };
  ratio = Math.min(2, devicePixelRatio || 1);
  const ro = new ResizeObserver(() => { for (const m of marks) m.w = m.t = undefined; resize() }); ro.observe(box);
  const io = new IntersectionObserver(e => { visible = e[0].isIntersecting; if (visible) wake() }); io.observe(box);
  canvas.addEventListener('webglcontextlost', e => { e.preventDefault(); if (!dead) { stop(); o.weak(true) } });
  W = box.clientWidth || 1; H = box.clientHeight || 1; canvas.width = W * ratio; canvas.height = H * ratio;
  targets();
  colors();
  return { set, restyle, fly, reset, zoom, send, stop, clear: () => { queue = []; dots = [] }, wake, remeasure: () => { for (const m of marks) m.w = m.t = undefined; wake() } };
};
return { create };
})();
