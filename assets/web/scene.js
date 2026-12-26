// The map as a scene in space (V-340): zones are plates, services pillars,
// requests points on arcs. Plain WebGL 2, no library. The labels are
// buttons of the page, so they can be read aloud and reached by keyboard.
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
HEAD + LIGHT + `in vec3 vP;in vec3 vN;in vec4 vC;in vec2 vF;uniform vec3 uShell;out vec4 o;
void main(){vec3 c=vF.x>vF.y+.004&&vF.y<.999?uShell:vC.rgb;c=lit(c,normalize(vN),vP);o=vec4(c+vC.rgb*vC.a*(.25+.75*vF.x),1.);}`];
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

const TIERS = { net: 2.7, proxy: 2.1, auth: 2.1, app: 1.4, db: .7, disk: 0, off: 0 };
const PITCH = [2.5, 2.15];

// `box` gets the canvas and the labels; `o` tells it what is chosen.
const create = (box, o) => {
  const canvas = document.createElement('canvas'), labels = document.createElement('div');
  canvas.className = 'gl'; canvas.tabIndex = 0; canvas.setAttribute('role', 'img'); labels.className = 'labels';
  const gl = canvas.getContext('webgl2', { antialias: true, alpha: false, failIfMajorPerformanceCaveat: !o.force });
  if (!gl) return null;
  box.replaceChildren(canvas, labels);
  const program = ([v, f]) => {
    const p = gl.createProgram();
    for (const [k, src] of [[gl.VERTEX_SHADER, v], [gl.FRAGMENT_SHADER, f]]) { const s = gl.createShader(k); gl.shaderSource(s, src); gl.compileShader(s); if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(s)); gl.attachShader(p, s) }
    gl.linkProgram(p); if (!gl.getProgramParameter(p, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(p));
    const at = {}; return { p, at: n => at[n] ??= gl.getUniformLocation(p, n) };
  };
  const P = { pillar: program(PILLAR), plate: program(PLATE), disc: program(DISC), wire: program(WIRE), point: program(POINT) };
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

  let nodes = [], byId = new Map(), links = [], plates = 0, wires = 0, size = [12, 8], paint = null, C = {}, light = false, dots = [], queue = [], W = 1, H = 1, ratio = 1;
  const cam = { yaw: -.5, pitch: .72, dist: 30, at: [0, 1, 0] }, want = { ...cam, at: [...cam.at] }; let home = null, focus = null;
  // Once somebody moved the view it is theirs: a new size does not put it back.
  let own = false;
  const colors = () => {
    const css = getComputedStyle(document.documentElement), v = n => rgb(css.getPropertyValue(n));
    light = css.colorScheme === 'light';
    C = Object.fromEntries(['bg', 'deep', 'lift', 'foam', 'cell', 'step', 'needs', 'backup', 'traffic', 'gone', 'good', 'warn', 'bad', 'zone', 'line1', 'gone2'].map(n => [n, v('--' + n)]));
    C.mirror = C.needs; C.floor = light ? [.985, 1, .995] : mix(C.lift, C.deep, .35); C.back = light ? mix(C.bg, C.lift, .35) : C.deep;
  };
  const tint = n => n.zone === 'db' ? C.needs : n.zone === 'disk' || n.zone === 'off' ? C.backup : n.zone === 'net' ? C.gone : n.zone === 'app' ? C.traffic : C.step;
  const vary = name => C[name.replace(/^var\(--|\)$/g, '')] || C.foam;

  // Where everything stands: plates from left to right, each a step lower.
  const layout = zones => {
    const mesh = []; let x = 0;
    const wall = (x0, x1, z0, z1, y) => {
      const r = .55, n = 7, edge = [];
      for (const [cx, cz, a] of [[x1 - r, z1 - r, 0], [x0 + r, z1 - r, 1], [x0 + r, z0 + r, 2], [x1 - r, z0 + r, 3]]) for (let i = 0; i <= n; i++) { const w = (a + i / n) * Math.PI / 2; edge.push([cx + Math.cos(w) * r, cz + Math.sin(w) * r, Math.cos(w), Math.sin(w)]) }
      const mx = (x0 + x1) / 2, mz = (z0 + z1) / 2, low = y - .42;
      edge.forEach((a, i) => { const b = edge[(i + 1) % edge.length]; mesh.push(mx, y, mz, 0, 1, 0, a[0], y, a[1], 0, 1, 0, b[0], y, b[1], 0, 1, 0); for (const [p, h] of [[a, y], [a, low], [b, y], [b, y], [a, low], [b, low]]) mesh.push(p[0], h, p[1], p[2], 0, p[3]) });
    };
    nodes = []; const heads = [], total = zones.map(([z, , all]) => { const l = all.filter(n => !n.of), cols = Math.max(1, Math.ceil(l.length / (z === 'app' ? 5 : 6))); return [cols, Math.ceil(l.length / cols), l.length < all.length ? 2.9 : 0] });
    const wide = total.reduce((t, [c, , m]) => t + (c + m) * PITCH[0] + .5 + 1.5, -1.5); let deep = 0;
    zones.forEach(([z, title, list], k) => {
      const [cols, rows, extra] = total[k], w = (cols + extra) * PITCH[0] + .5, apart = extra ? PITCH[1] * 1.6 : PITCH[1], d = Math.max((rows - 1) * apart + PITCH[1] + .5, 3), x0 = x - wide / 2, y = TIERS[z] ?? 0; deep = Math.max(deep, d);
      wall(x0, x0 + w, -d / 2, d / 2, y);
      heads.push({ title, p: [x0 + w / 2, y, d / 2 + .1] });
      const own = list.filter(n => !n.of), add = (n, p, r) => nodes.push({ n, id: n.id, zone: z, p, r, h: 1, glow: 0, flash: C.foam, open: 0, off: 0 });
      own.forEach((n, i) => {
        const c = Math.floor(i / rows), r = i % rows, here = Math.min(rows, own.length - c * rows), at = [x0 + .25 + (c + .5) * PITCH[0], y, (r - (here - 1) / 2) * apart];
        add(n, at, n.mirror ? .34 : z === 'disk' ? .72 : .56);
        // The disks of a mirror stand close together on a step of their own.
        const twins = list.filter(m => m.of === n.id);
        if (!twins.length) return;
        const gap = 3.6, x1 = x0 + .25 + (cols + 1.2) * PITCH[0] - (twins.length - 1) / 2 * gap, half = (twins.length - 1) / 2 * gap;
        wall(x1 - .95, x1 + 2 * half + .95, at[2] - .95, at[2] + .95, y + .2);
        // Every second name one line higher, or they would cover each other.
        twins.forEach((m, j) => { add(m, [x1 + j * gap, y + .2, at[2]], .66); nodes.at(-1).lift = j % 2 });
      });
      x += w + 1.5;
    });
    byId = new Map(nodes.map(n => [n.id, n])); size = [wide, deep];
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
      const c = [...(l.dead ? C.gone2 : C[l.kind] || C.foam), l.off ? .05 : bond ? 1 : l.hot ? .95 : light ? .42 : .34], w = bond ? 7 : (l.hot ? 2.2 : 1.2) + Math.min(4, l.w || 0);
      for (const shift of bond ? [-.2, .2] : [0]) {
        const row = [], at = t => { const p = f(t); return [p[0], p[1], p[2] + shift] };
        for (let i = 0; i <= N; i++) { const p = at(i / N), q = i < N ? at((i + 1) / N) : at(1).map((x, k) => x + (x - at(1 - 1 / N)[k])); row.push([p, q]) }
        for (let i = 0; i < N; i++) { const v = (k, s) => out.push(...row[k][0], ...row[k][1], s, w, ...c); v(i, -1); v(i, 1); v(i + 1, -1); v(i + 1, -1); v(i, 1); v(i + 1, 1) }
      }
    }
    gl.bindBuffer(gl.ARRAY_BUFFER, wireB); gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(out), gl.DYNAMIC_DRAW); wires = out.length / 12;
  };
  let heads = [], marks = [];
  const el = (tag, cls, ...kids) => { const e = document.createElement(tag); e.className = cls; e.append(...kids); return e };
  const set = (zones, wiresOf, view) => {
    paint = view; colors();
    const before = new Map(nodes.map(n => [n.id, n])), active = document.activeElement?.dataset?.n, shape = zones.map(z => z[2].map(n => n.id).join()).join('|');
    const tops = layout(zones), most = Math.max(1, ...nodes.map(n => n.n.load || 0));
    for (const n of nodes) {
      n.h = n.n.mirror ? .35 : n.n.of ? 1.3 : n.zone === 'disk' ? 1.9 : n.zone === 'net' ? .5 : n.zone === 'off' ? 1.2 : .55 + 2.3 * Math.sqrt((n.n.load || 0) / most);
      n.fill = n.n.disk?.all ? n.n.disk.used / n.n.disk.all : 1; const old = before.get(n.id); if (old) { n.open = old.open; n.glow = old.glow; n.flash = old.flash }
    }
    links = wiresOf;
    if (set.shape !== shape) {
      set.shape = shape; labels.replaceChildren();
      heads = tops.map(t => { const e = el('span', 'head', t.title); labels.append(e); return { ...t, e } });
      if (!home) { fit(); Object.assign(cam, want, { at: [...want.at] }) } else fit(true);
    } else heads.forEach((x, i) => { x.p = tops[i].p });
    labels.querySelectorAll('.mark').forEach(e => e.remove());
    marks = nodes.map(n => { const e = o.label(n.n); e.className = 'mark node gone'; labels.append(e); return { n, e, show: null } });
    if (active) labels.querySelector(`[data-n="${CSS.escape(active)}"]`)?.focus({ preventScroll: true });
    restyle(); wake();
  };
  const restyle = () => { if (!paint) return; colors(); for (const l of links) Object.assign(l, paint.link(l)); wiring(); wake() };

  // ---- the camera
  // Turned so that everything fits with room for the labels.
  const fit = keep => {
    const tall = W / H < 1.1, c = { yaw: tall ? -1.45 : -.32, pitch: tall ? .85 : .92, dist: 30, at: [0, 1, 0] }, body = nodes.flatMap(n => [-1, 1].flatMap(k => [[n.p[0] + k, n.p[1], n.p[2] + k], [n.p[0] - k, n.p[1] + n.h, n.p[2] + k]]));
    const sx = 1 - Math.min(.3, 90 / W), sy = 1 - Math.min(.3, 70 / H), f = 1 / Math.tan(.3);
    for (let k = 0; k < 14 && body.length; k++) {
      const back = [Math.sin(c.yaw) * Math.cos(c.pitch), Math.sin(c.pitch), Math.cos(c.yaw) * Math.cos(c.pitch)], right = unit(cross([0, 1, 0], back)), up = cross(back, right);
      const seen = body.map(p => { const d = sub(p, c.at), z = c.dist - dot(d, back); return [dot(d, right) / z * f / (W / H), dot(d, up) / z * f] }), low = i => Math.min(...seen.map(p => p[i])), high = i => Math.max(...seen.map(p => p[i]));
      const mx = (low(0) + high(0)) / 2 * c.dist / f * (W / H), my = (low(1) + high(1)) / 2 * c.dist / f;
      c.at = c.at.map((v, i) => v + right[i] * mx + up[i] * my); c.dist *= Math.max((high(0) - low(0)) / 2 / sx, (high(1) - low(1)) / 2 / sy);
    }
    home = c; if (!keep) { Object.assign(want, home, { at: [...home.at] }); focus = null }
  };
  const fly = id => { const n = byId.get(id); if (!n) return; focus = id; own = true; want.at = [n.p[0], n.p[1] + .6, n.p[2]]; want.dist = 9.5; want.pitch = .62; wake() };
  const near = () => clamp((15 - cam.dist) / 4, 0, 1);
  const move = (dx, dy) => { own = true; const k = want.dist * 2 * Math.tan(.3) / H, c = Math.cos(want.yaw), s = Math.sin(want.yaw), t = Math.max(.25, Math.abs(Math.sin(want.pitch + .15))); want.at[0] = clamp(want.at[0] - (dx * c + dy * s / t) * k, -size[0], size[0]); want.at[2] = clamp(want.at[2] - (-dx * s + dy * c / t) * k, -size[1] * 2, size[1] * 2); wake() };
  const turn = (dx, dy) => { own = true; want.yaw -= dx * .006; want.pitch = clamp(want.pitch + dy * .005, -1.5, 1.5); wake() };
  const zoom = f => { own = true; want.dist = clamp(want.dist * f, 2, (home?.dist || 30) * 4); wake() };
  // Zooms towards a point of the picture, so that the edges can be reached.
  const toward = (f, [x, y]) => { const was = want.dist; zoom(f); const k = 1 - want.dist / was; move((W / 2 - x) * k, (H / 2 - y) * k) };
  let view = null, eye = [0, 0, 0];
  const project = p => { const m = view, w = m[3] * p[0] + m[7] * p[1] + m[11] * p[2] + m[15]; if (w <= .1) return null; return [((m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12]) / w * .5 + .5) * W, (.5 - (m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13]) / w * .5) * H, w] };
  const pick = (x, y) => { let best = null, far = 1e9; for (const n of nodes) { const a = project(n.p), b = project([n.p[0], n.p[1] + n.h, n.p[2]]); if (!a || !b) continue; const r = Math.max(14, n.r / a[2] * H / (2 * Math.tan(.3))), dx = b[0] - a[0], dy = b[1] - a[1], t = clamp(((x - a[0]) * dx + (y - a[1]) * dy) / (dx * dx + dy * dy || 1), 0, 1); if (Math.hypot(x - a[0] - dx * t, y - a[1] - dy * t) < r && a[2] < far) { far = a[2]; best = n.id } } return best };

  const fingers = new Map(); let moved = 0, span = 0, armed = false;
  const place = e => { const r = canvas.getBoundingClientRect(); return [e.clientX - r.left, e.clientY - r.top] };
  canvas.addEventListener('pointerdown', e => { fingers.set(e.pointerId, place(e)); moved = 0; span = 0; armed = true; canvas.setPointerCapture(e.pointerId) });
  canvas.addEventListener('pointermove', e => {
    const was = fingers.get(e.pointerId), now = place(e);
    if (!was) { canvas.style.cursor = pick(...now) ? 'pointer' : 'grab'; return }
    const dx = now[0] - was[0], dy = now[1] - was[1]; moved += Math.abs(dx) + Math.abs(dy); fingers.set(e.pointerId, now);
    if (fingers.size === 2) { const [a, b] = [...fingers.values()], d = Math.hypot(a[0] - b[0], a[1] - b[1]); if (span) toward(span / d, [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2]); span = d; move(dx / 2, dy / 2) }
    else if (e.buttons & 6 || e.shiftKey) move(dx, dy); // Up and down with one finger belongs to the page, except in full screen.
    else turn(dx, e.pointerType === 'touch' && !document.fullscreenElement ? 0 : dy);
  });
  const up = e => { if (e.type === 'pointerup' && fingers.size === 1 && moved < 6) { const id = pick(...place(e)); if (id) o.pick(id) } fingers.delete(e.pointerId); span = 0 };
  canvas.addEventListener('pointerup', up); canvas.addEventListener('pointercancel', up);
  canvas.addEventListener('contextmenu', e => e.preventDefault());
  canvas.addEventListener('dblclick', e => { const id = pick(...place(e)); if (id) fly(id); else reset() });
  // The wheel belongs to the page until somebody clicked into the scene.
  box.addEventListener('wheel', e => { if (!armed && !e.ctrlKey && !document.fullscreenElement) return; e.preventDefault(); toward(Math.exp(clamp(e.deltaY, -120, 120) * .0022), place(e)) }, { passive: false });
  box.addEventListener('pointerleave', e => { if (e.pointerType === 'mouse') armed = false });
  canvas.addEventListener('keydown', e => { const k = { ArrowLeft: () => turn(-24, 0), ArrowRight: () => turn(24, 0), ArrowUp: () => turn(0, 24), ArrowDown: () => turn(0, -24), '+': () => zoom(.85), '-': () => zoom(1.18), Home: () => reset() }[e.key]; if (k) { e.preventDefault(); k() } });
  const reset = () => { own = false; fit(); wake() };

  // ---- requests and other travellers
  const send = (path, color, at, kind) => { if (queue.length < 4000) queue.push({ path, color, at, kind }) };
  const depart = now => {
    let rest = null;
    for (const q of queue) if (q.at <= now) { if (dots.length < 900) dots.push({ ...q, leg: 0, t: 0, v: q.kind ? .5 : .8 + Math.random() * .25, side: (Math.random() - .5) * .22 }) } else (rest ??= []).push(q);
    queue = rest || [];
  };
  const travel = (dt, out) => {
    const known = new Map(), way = (a, b) => { const k = a + '|' + b; if (!known.has(k)) known.set(k, curve(a, b)); return known.get(k) };
    dots = dots.filter(d => {
      d.t += dt * d.v; const [a, b] = [d.path[d.leg], d.path[d.leg + 1]];
      if (d.t >= 1) { const n = byId.get(b); if (d.leg + 2 >= d.path.length) { if (n) { n.glow = 1; n.flash = vary(d.color) } return false } d.leg++; d.t = 0; return true }
      const f = way(a, b); if (!f) return false; const c = vary(d.color);
      for (let i = 0; i < 6; i++) { const t = d.t - i * .02; if (t < 0) break; const p = f(t); out.push(p[0] + d.side, p[1], p[2] + d.side, (d.kind ? .2 : .27) * (1 - i * .13), ...c, (1 - i * .16) * .95) }
      return true;
    });
  };

  // ---- a picture
  let awake = false, visible = true, last = 0, slow = 0, frames = 0, still = 0, dead = false;
  const wake = () => { still = 0; if (!awake && visible && !dead) { awake = true; last = performance.now(); requestAnimationFrame(frame) } };
  const uniforms = p => { gl.useProgram(p.p); gl.uniformMatrix4fv(p.at('uView'), false, view); gl.uniform3fv(p.at('uFog'), C.back); gl.uniform1f(p.at('uDim'), 0); gl.uniform3fv(p.at('uEye'), eye); gl.uniform1f(p.at('uFar'), Math.max(home?.dist || 30, cam.dist)) };
  const frame = now => {
    awake = false; if (dead || !visible || !paint) return;
    const gap = now - last, dt = Math.min(.06, gap / 1000); last = now;
    // A device that cannot follow gets fewer pixels, then the flat map.
    if (gap < 500 && ++frames > 20) { slow += gap > 70 ? 1 : slow > 0 ? -1 : 0; if (slow > 50) { slow = 0; frames = 0; if (ratio > 1) { ratio = 1; resize() } else if (!o.force) { stop(); o.weak(); return } } }
    const ease = 1 - Math.exp(-dt * 7); let moving = queue.length || dots.length;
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
    gl.viewport(0, 0, canvas.width, canvas.height); gl.clearColor(...C.back, 1); gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT); gl.enable(gl.DEPTH_TEST); gl.disable(gl.BLEND);
    uniforms(P.plate); gl.uniform3fv(P.plate.at('uColor'), C.floor); gl.bindVertexArray(vPlate);
    const under = eye[1] < 0; gl.uniform1f(P.plate.at('uAlpha'), under ? .3 : 1); if (under) { gl.enable(gl.BLEND); gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA); gl.depthMask(false) } gl.drawArrays(gl.TRIANGLES, 0, plates); gl.depthMask(true);
    gl.enable(gl.BLEND); gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA); gl.depthMask(false);
    uniforms(P.disc); gl.uniform3fv(P.disc.at('uShade'), light ? [.1, .25, .25] : [0, .03, .04]); gl.bindVertexArray(vDisc); gl.bindBuffer(gl.ARRAY_BUFFER, inst); gl.bufferData(gl.ARRAY_BUFFER, disc, gl.DYNAMIC_DRAW); gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, k);
    gl.depthMask(true); gl.disable(gl.BLEND);
    uniforms(P.pillar); gl.uniform3fv(P.pillar.at('uShell'), mix(C.lift, C.back, .1)); gl.bindVertexArray(vPillar); gl.bindBuffer(gl.ARRAY_BUFFER, inst); gl.bufferData(gl.ARRAY_BUFFER, pill, gl.DYNAMIC_DRAW); gl.drawArraysInstanced(gl.TRIANGLES, 0, tube.length / 6, count);
    gl.enable(gl.BLEND); gl.depthMask(false);
    if (wires) { uniforms(P.wire); gl.uniform2f(P.wire.at('uSize'), W, H); gl.bindVertexArray(vWire); gl.drawArrays(gl.TRIANGLES, 0, wires) }
    if (points.length) { if (!light) gl.blendFunc(gl.SRC_ALPHA, gl.ONE); uniforms(P.point); gl.uniform1f(P.point.at('uScale'), canvas.height / .62); gl.bindVertexArray(vPoint); gl.bindBuffer(gl.ARRAY_BUFFER, pointB); gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(points), gl.DYNAMIC_DRAW); gl.drawArrays(gl.POINTS, 0, points.length / 8); gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA) }
    gl.depthMask(true); gl.bindVertexArray(null);
    name(inner);
    if (moving) still = 0;
    // Nothing moves: the next picture only when something happens.
    if (still++ < 4) { awake = true; requestAnimationFrame(frame) } else if (queue.length) setTimeout(wake, 200);
  };
  // Labels that would cover a more important one step back.
  let parts = [];
  const name = inner => {
    // On a narrow screen only the symbols stand in the whole map: a name comes
    // with a tap, with a failure or when one goes near.
    const bare = W < 600 && cam.dist > (home?.dist || 30) * .65;
    if (labels.classList.contains('bare') !== bare) { labels.classList.toggle('bare', bare); for (const m of marks) m.w = m.t = undefined }
    const taken = [], free = (x, y, w, h) => { const r = [x - w / 2, y, x + w / 2, y + h]; if (taken.some(t => r[0] < t[2] && r[2] > t[0] && r[1] < t[3] && r[3] > t[1])) return false; taken.push(r); return true };
    const list = marks.map(m => { const st = paint.node(m.n.n), p = project([m.n.p[0], m.n.top + .12, m.n.p[2]]); return { m, st, p, rank: (st.selected ? 1e6 : 0) + (st.down ? 1e5 : 0) + (m.n.open > .3 ? 1e7 : 0) + (m.n.zone === 'disk' ? 500 : m.n.zone === 'app' ? 200 : 300) - (p ? p[2] : 1e3) } }).sort((a, b) => b.rank - a.rank);
    for (const { m, st, p } of list) {
      m.w ??= m.e.offsetWidth || 90; m.t ??= m.e.offsetHeight || 38;
      const inside = p && p[0] > -40 && p[0] < W + 40 && p[1] > -20 && p[1] < H + 40, y = p ? p[1] - m.t * (1 + (m.n.lift || 0)) - 6 : 0, ok = inside && free(p[0], y, m.w * .94, m.t * .9);
      if (p) m.e.style.transform = `translate(${(p[0] - m.w / 2).toFixed(1)}px,${y.toFixed(1)}px)`;
      const how = 'mark node' + (ok ? '' : inside ? ' back' : ' gone') + (st.off ? ' off' : '') + (st.down ? ' down' : ''); if (m.e.className !== how) m.e.className = how;
      if (m.pressed !== st.selected) { m.pressed = st.selected; m.e.setAttribute('aria-pressed', String(!!st.selected)) }
      if (m.color !== st.color) { m.color = st.color; m.e.style.setProperty('--s', st.color) }
    }
    for (const x of heads) { const p = project(x.p); if (p) x.e.style.transform = `translate(-50%,0) translate(${p[0].toFixed(1)}px,${(p[1] + 8).toFixed(1)}px)`; x.e.hidden = !p || near() > .6 }
    if (parts.length !== inner.length || parts.some((q, i) => q.id !== inner[i].x.name)) { parts.forEach(q => q.e.remove()); parts = inner.map(i => { const e = el('span', 'part', i.x.name); labels.append(e); return { id: i.x.name, e } }) }
    inner.forEach((i, n) => { const p = project(i.p), e = parts[n].e; if (p) { const w = i.x.name.length * 7 + 12; e.style.transform = `translate(-50%,-100%) translate(${p[0].toFixed(1)}px,${(p[1] - 4).toFixed(1)}px)`; e.classList.toggle('back', !free(p[0], p[1] - 24, w, 20)) } });
  };
  const resize = () => { const w = box.clientWidth, h = box.clientHeight; if (!w || !h) return; W = w; H = h; canvas.width = Math.round(w * ratio); canvas.height = Math.round(h * ratio); fit(own); wake() };
  const stop = () => { dead = true; ro.disconnect(); io.disconnect(); gl.getExtension('WEBGL_lose_context')?.loseContext(); box.replaceChildren() };
  ratio = Math.min(2, devicePixelRatio || 1);
  const ro = new ResizeObserver(() => { for (const m of marks) m.w = m.t = undefined; resize() }); ro.observe(box);
  const io = new IntersectionObserver(e => { visible = e[0].isIntersecting; if (visible) wake() }); io.observe(box);
  canvas.addEventListener('webglcontextlost', e => { e.preventDefault(); if (!dead) { stop(); o.weak() } });
  W = box.clientWidth || 1; H = box.clientHeight || 1; canvas.width = W * ratio; canvas.height = H * ratio;
  colors();
  return { set, restyle, fly, reset, zoom, send, stop, clear: () => { queue = []; dots = [] }, wake, remeasure: () => { for (const m of marks) m.w = m.t = undefined; wake() } };
};
return { create };
})();
