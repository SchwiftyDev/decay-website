// The /character body preview. It reads the static DBAV preview bundles the
// Blender exporter writes under /static/models, draws the body the form has
// selected, and lets a pointer or the arrow keys turn it. Nothing here is
// inline and nothing is fetched until the island is actually on the page.
const canvas = document.querySelector("#character-preview");
if (canvas) {
  const section = canvas.closest(".character__viewer");
  const status = document.querySelector("#character-preview-status");
  if (
    navigator.connection?.saveData ||
    !window.matchMedia("(min-width: 40.0625rem)").matches
  ) {
    if (section) section.hidden = true;
  } else {
    start(canvas, status);
  }
}

function start(canvas, status) {
  const fail = (message) => {
    if (status) status.textContent = message;
    canvas.setAttribute("aria-busy", "false");
  };
  // `preserveDrawingBuffer` is what lets the poster button read the frame back after the browser has composited it.
  const gl = canvas.getContext("webgl2", {
    alpha: false,
    antialias: true,
    preserveDrawingBuffer: true,
  });
  if (!gl) {
    fail(canvas.dataset.unavailable);
    return;
  }
  const select = document.querySelector("#character-body");
  const modelA = canvas.dataset.modelA;
  const modelB = canvas.dataset.modelB;
  const bodyA = canvas.dataset.bodyA;
  const bodyB = canvas.dataset.bodyB;
  // The worn pieces, as preview bundles beside the body: one list per body, because a garment is fitted to each.
  const garmentsA = (canvas.dataset.garmentsA || "").split(/\s+/).filter(Boolean);
  const garmentsB = (canvas.dataset.garmentsB || "").split(/\s+/).filter(Boolean);
  const wornGarments = () => (select?.value === bodyB ? garmentsB : garmentsA);
  const loading = canvas.dataset.loading || "";
  const unavailable = canvas.dataset.unavailable || "";
  // The page's own poster button, if it has one; it stays hidden until there is a frame worth saving.
  const poster = canvas.closest(".character__viewer")?.querySelector("[data-poster]");

  const vertex = `#version 300 es
layout(location=0) in vec3 p;
layout(location=1) in vec3 n;
uniform mat4 model, view, projection;
out vec3 normal;
void main() {
  normal = mat3(model) * n;
  gl_Position = projection * view * model * vec4(p, 1.0);
}`;
  const fragment = `#version 300 es
precision highp float;
in vec3 normal;
uniform vec3 colour;
out vec4 outColor;
void main() {
  vec3 n = normalize(normal);
  vec3 key = normalize(vec3(-0.35, 0.55, 0.75));
  vec3 fill = normalize(vec3(0.60, -0.25, 0.35));
  float lit = max(dot(n, key), 0.0);
  float bounce = max(dot(n, fill), 0.0);
  vec3 c = colour * (0.32 + 0.68 * lit) + vec3(0.14, 0.16, 0.20) * bounce;
  outColor = vec4(pow(c, vec3(1.0 / 2.2)), 1.0);
}`;

  const compile = (type, source) => {
    const shader = gl.createShader(type);
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
      throw new Error(gl.getShaderInfoLog(shader) || "shader");
    }
    return shader;
  };
  let program;
  try {
    program = gl.createProgram();
    gl.attachShader(program, compile(gl.VERTEX_SHADER, vertex));
    gl.attachShader(program, compile(gl.FRAGMENT_SHADER, fragment));
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
      throw new Error(gl.getProgramInfoLog(program) || "link");
    }
  } catch {
    fail(unavailable);
    return;
  }
  const uniform = {
    model: gl.getUniformLocation(program, "model"),
    view: gl.getUniformLocation(program, "view"),
    projection: gl.getUniformLocation(program, "projection"),
    colour: gl.getUniformLocation(program, "colour"),
  };

  const identity = () =>
    new Float32Array([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]);
  const multiply = (a, b) => {
    const out = new Float32Array(16);
    for (let column = 0; column < 4; column += 1) {
      for (let row = 0; row < 4; row += 1) {
        let sum = 0;
        for (let k = 0; k < 4; k += 1) {
          sum += a[k * 4 + row] * b[column * 4 + k];
        }
        out[column * 4 + row] = sum;
      }
    }
    return out;
  };
  const translate = (x, y, z) => {
    const out = identity();
    out[12] = x;
    out[13] = y;
    out[14] = z;
    return out;
  };
  const scale = (value) => {
    const out = identity();
    out[0] = value;
    out[5] = value;
    out[10] = value;
    return out;
  };
  const rotateX = (angle) => {
    const out = identity();
    const c = Math.cos(angle);
    const s = Math.sin(angle);
    out[5] = c;
    out[6] = s;
    out[9] = -s;
    out[10] = c;
    return out;
  };
  const rotateY = (angle) => {
    const out = identity();
    const c = Math.cos(angle);
    const s = Math.sin(angle);
    out[0] = c;
    out[2] = -s;
    out[8] = s;
    out[10] = c;
    return out;
  };
  const perspective = (fov, aspect, near, far) => {
    const f = 1 / Math.tan(fov / 2);
    const nf = 1 / (near - far);
    return new Float32Array([
      f / aspect, 0, 0, 0,
      0, f, 0, 0,
      0, 0, (far + near) * nf, -1,
      0, 0, 2 * far * near * nf, 0,
    ]);
  };

  const parseGlb = (buffer) => {
    const view = new DataView(buffer);
    if (view.getUint32(0, true) !== 0x46546c67) throw new Error("not a glb");
    let offset = 12;
    let json = null;
    let binary = null;
    while (offset < buffer.byteLength) {
      const length = view.getUint32(offset, true);
      const type = view.getUint32(offset + 4, true);
      offset += 8;
      const chunk = buffer.slice(offset, offset + length);
      offset += length;
      if (type === 0x4e4f534a) json = JSON.parse(new TextDecoder().decode(chunk));
      if (type === 0x004e4942) binary = chunk;
    }
    if (!json || !binary) throw new Error("incomplete glb");
    return { json, binary };
  };

  const readAccessor = (gltf, index) => {
    const accessor = gltf.json.accessors[index];
    const view = gltf.json.bufferViews[accessor.bufferView];
    const width = { SCALAR: 1, VEC2: 2, VEC3: 3, VEC4: 4 }[accessor.type];
    const size = { 5120: 1, 5121: 1, 5122: 2, 5123: 2, 5125: 4, 5126: 4 }[
      accessor.componentType
    ];
    const method = {
      5120: "getInt8",
      5121: "getUint8",
      5122: "getInt16",
      5123: "getUint16",
      5125: "getUint32",
      5126: "getFloat32",
    }[accessor.componentType];
    const normal = { 5120: 127, 5121: 255, 5122: 32767, 5123: 65535 }[
      accessor.componentType
    ];
    const data = new DataView(gltf.binary);
    const stride = view.byteStride || width * size;
    const base = (view.byteOffset || 0) + (accessor.byteOffset || 0);
    const out = new Float32Array(accessor.count * width);
    for (let i = 0; i < accessor.count; i += 1) {
      for (let c = 0; c < width; c += 1) {
        let value = data[method](base + i * stride + c * size, true);
        if (accessor.normalized && normal) {
          value = Math.max(value / normal, -1);
        }
        out[i * width + c] = value;
      }
    }
    return out;
  };

  // One drawn piece's adjustment: seven whole numbers in millimetres, millidegrees and per-mille.
  const adjustOf = (text) => {
    if (!text || text === "-") return null;
    const parts = text.split(",").map(Number);
    if (parts.length !== 7 || parts.some((value) => !Number.isFinite(value))) {
      return null;
    }
    return {
      t: [parts[0] / 1000, parts[1] / 1000, parts[2] / 1000],
      r: parts.slice(3, 6).map((value) => (value / 1000) * (Math.PI / 180)),
      s: parts[6] / 1000,
    };
  };

  // The piece's vertices moved by its adjustment, about its own centre so a rotation turns a hat rather than swinging it
  // around the body's origin. Normals keep the garment's own shading: at these scales the difference is not visible.
  const moved = (positions, adjust) => {
    const count = positions.length / 3;
    if (count === 0) return positions;
    const centre = [0, 0, 0];
    for (let i = 0; i < positions.length; i += 3) {
      for (let axis = 0; axis < 3; axis += 1) {
        centre[axis] += positions[i + axis] / count;
      }
    }
    const [rx, ry, rz] = adjust.r;
    const cx = Math.cos(rx);
    const sx = Math.sin(rx);
    const cy = Math.cos(ry);
    const sy = Math.sin(ry);
    const cz = Math.cos(rz);
    const sz = Math.sin(rz);
    const out = new Float32Array(positions.length);
    for (let i = 0; i < positions.length; i += 3) {
      let x = (positions[i] - centre[0]) * adjust.s;
      let y = (positions[i + 1] - centre[1]) * adjust.s;
      let z = (positions[i + 2] - centre[2]) * adjust.s;
      let nx = x * cz - y * sz;
      let ny = x * sz + y * cz;
      x = nx;
      y = ny;
      nx = x * cy + z * sy;
      let nz = -x * sy + z * cy;
      x = nx;
      z = nz;
      ny = y * cx - z * sx;
      nz = y * sx + z * cx;
      out[i] = x + centre[0] + adjust.t[0];
      out[i + 1] = ny + centre[1] + adjust.t[1];
      out[i + 2] = nz + centre[2] + adjust.t[2];
    }
    return out;
  };

  const build = (gltf, adjust) => {
    const draws = [];
    const min = [Infinity, Infinity, Infinity];
    const max = [-Infinity, -Infinity, -Infinity];
    for (const mesh of gltf.json.meshes || []) {
      for (const primitive of mesh.primitives || []) {
        const raw = readAccessor(gltf, primitive.attributes.POSITION);
        const positions = adjust ? moved(raw, adjust) : raw;
        const normals = primitive.attributes.NORMAL
          ? readAccessor(gltf, primitive.attributes.NORMAL)
          : new Float32Array(positions.length);
        for (let i = 0; i < positions.length; i += 3) {
          for (let axis = 0; axis < 3; axis += 1) {
            min[axis] = Math.min(min[axis], positions[i + axis]);
            max[axis] = Math.max(max[axis], positions[i + axis]);
          }
        }
        const indices = primitive.indices === undefined
          ? Uint32Array.from({ length: positions.length / 3 }, (_, i) => i)
          : Uint32Array.from(readAccessor(gltf, primitive.indices), Math.round);
        const vao = gl.createVertexArray();
        gl.bindVertexArray(vao);
        const positionBuffer = gl.createBuffer();
        gl.bindBuffer(gl.ARRAY_BUFFER, positionBuffer);
        gl.bufferData(gl.ARRAY_BUFFER, positions, gl.STATIC_DRAW);
        gl.enableVertexAttribArray(0);
        gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 0, 0);
        const normalBuffer = gl.createBuffer();
        gl.bindBuffer(gl.ARRAY_BUFFER, normalBuffer);
        gl.bufferData(gl.ARRAY_BUFFER, normals, gl.STATIC_DRAW);
        gl.enableVertexAttribArray(1);
        gl.vertexAttribPointer(1, 3, gl.FLOAT, false, 0, 0);
        const indexBuffer = gl.createBuffer();
        gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, indexBuffer);
        gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, indices, gl.STATIC_DRAW);
        gl.bindVertexArray(null);
        const material = gltf.json.materials?.[primitive.material];
        draws.push({
          vao,
          count: indices.length,
          colour: material?.pbrMetallicRoughness?.baseColorFactor || [0.8, 0.75, 0.7, 1],
        });
      }
    }
    return { draws, min, max };
  };

  let scene = null;
  let yaw = -0.35;
  let pitch = 0.05;
  let dragging = false;
  let lastX = 0;
  let lastY = 0;
  let generation = 0;
  const cached = new Map();

  const resize = () => {
    const ratio = Math.min(window.devicePixelRatio || 1, 2);
    const width = Math.max(1, Math.round(canvas.clientWidth * ratio));
    const height = Math.max(1, Math.round(canvas.clientHeight * ratio));
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width;
      canvas.height = height;
    }
  };

  const draw = () => {
    resize();
    gl.viewport(0, 0, canvas.width, canvas.height);
    gl.clearColor(0.055, 0.06, 0.07, 1);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    if (!scene) return;
    const centre = scene.min.map((value, index) => (value + scene.max[index]) / 2);
    const span = Math.max(
      scene.max[0] - scene.min[0],
      scene.max[1] - scene.min[1],
      scene.max[2] - scene.min[2],
      0.001,
    );
    const model = multiply(
      rotateY(yaw),
      multiply(
        rotateX(pitch),
        multiply(scale(1.35 / span), translate(-centre[0], -centre[1], -centre[2])),
      ),
    );
    const view = translate(0, 0, -3.2);
    const projection = perspective(
      (32 * Math.PI) / 180,
      canvas.width / canvas.height,
      0.01,
      100,
    );
    gl.useProgram(program);
    gl.uniformMatrix4fv(uniform.model, false, model);
    gl.uniformMatrix4fv(uniform.view, false, view);
    gl.uniformMatrix4fv(uniform.projection, false, projection);
    for (const item of scene.draws) {
      gl.bindVertexArray(item.vao);
      gl.uniform3fv(uniform.colour, item.colour);
      gl.drawElements(gl.TRIANGLES, item.count, gl.UNSIGNED_INT, 0);
    }
    gl.bindVertexArray(null);
  };

  const parseCached = (url) => {
    let parsed = cached.get(url);
    if (!parsed) {
      parsed = fetch(url, { credentials: "same-origin" }).then((response) => {
        if (!response.ok) throw new Error(String(response.status));
        return response.arrayBuffer();
      }).then(parseGlb);
      cached.set(url, parsed);
    }
    return parsed;
  };

  const load = async (url) => {
    const token = ++generation;
    if (status) status.textContent = loading;
    canvas.setAttribute("aria-busy", "true");
    try {
      const gltf = await parseCached(url);
      if (token !== generation) return;
      const body = build(gltf);
      // Every worn piece shares the body's space, so it draws with the body's own centring and scale.
      const adjusts = (canvas.dataset.adjusts || "").split(/\s+/).filter(Boolean);
      for (const [index, garmentUrl] of wornGarments().entries()) {
        const garment = build(await parseCached(garmentUrl), adjustOf(adjusts[index]));
        if (token !== generation) return;
        body.draws.push(...garment.draws);
      }
      scene = body;
      draw();
      if (poster) poster.hidden = false;
      if (status) status.textContent = "";
    } catch {
      if (token === generation) fail(unavailable);
    } finally {
      if (token === generation) canvas.setAttribute("aria-busy", "false");
    }
  };

  const currentUrl = () => (select?.value === bodyB ? modelB : modelA);
  select?.addEventListener("change", () => load(currentUrl()));
  // A wardrobe change redraws immediately, so choosing a hat shows the hat rather than waiting for a save.
  for (const slot of document.querySelectorAll('select[id^="slot-"]')) {
    slot.addEventListener("change", () => load(currentUrl()));
  }

  canvas.addEventListener("pointerdown", (event) => {
    dragging = true;
    lastX = event.clientX;
    lastY = event.clientY;
    canvas.setPointerCapture(event.pointerId);
  });
  canvas.addEventListener("pointermove", (event) => {
    if (!dragging) return;
    yaw += (event.clientX - lastX) * 0.01;
    pitch = Math.max(-0.6, Math.min(0.6, pitch + (event.clientY - lastY) * 0.01));
    lastX = event.clientX;
    lastY = event.clientY;
    draw();
  });
  const release = () => { dragging = false; };
  canvas.addEventListener("pointerup", release);
  canvas.addEventListener("pointercancel", release);
  canvas.addEventListener("keydown", (event) => {
    const step = 0.12;
    if (event.key === "ArrowLeft") yaw += step;
    else if (event.key === "ArrowRight") yaw -= step;
    else if (event.key === "ArrowUp") pitch = Math.max(-0.6, pitch - step);
    else if (event.key === "ArrowDown") pitch = Math.min(0.6, pitch + step);
    else if (event.key === "Home") { yaw = -0.35; pitch = 0.05; }
    else return;
    event.preventDefault();
    draw();
  });
  // The poster is the frame on screen, read back as a PNG. Drawing first means the click never saves a stale or
  // blank buffer, whatever the browser did to it since the last paint.
  poster?.addEventListener("click", () => {
    draw();
    canvas.toBlob((blob) => {
      if (!blob) {
        fail(unavailable);
        return;
      }
      const link = document.createElement("a");
      link.href = URL.createObjectURL(blob);
      link.download = "decay-look.png";
      document.body.append(link);
      link.click();
      link.remove();
      setTimeout(() => URL.revokeObjectURL(link.href), 10000);
    }, "image/png");
  });
  new ResizeObserver(draw).observe(canvas);
  gl.enable(gl.DEPTH_TEST);
  gl.disable(gl.CULL_FACE);
  load(currentUrl());
}
