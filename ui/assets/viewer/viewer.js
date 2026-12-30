const q = new URLSearchParams(location.search);
const kind = q.get('kind') || '';
const theme = q.get('theme') || '';
if (theme) document.documentElement.dataset.theme = theme;
const host = document.getElementById('host');
const note = document.getElementById('note');
const post = (o) => {
  try {
    window.ipc.postMessage(JSON.stringify(o));
  } catch (e) {}
};
const say = (t, extra) => post(Object.assign({ t }, extra || {}));
const why = (e) => String((e && e.message) || e);
const fail = (e) => {
  note.hidden = false;
  note.textContent = 'This file could not be displayed.\n' + why(e);
  say('failed', { why: why(e) });
};
const dpr = () => window.devicePixelRatio || 1;
const at = (path) => new URL(path, location.href).href;
let viewer = null;

function onResize(fn) {
  let timer = 0;
  const run = () => {
    clearTimeout(timer);
    timer = setTimeout(() => Promise.resolve().then(fn).catch(fail), 150);
  };
  new ResizeObserver(run).observe(host);
}

function arrowKeys(step) {
  window.addEventListener('keydown', (e) => {
    if (e.target && /^(INPUT|TEXTAREA|SELECT)$/.test(e.target.tagName)) return;
    let d = 0;
    if (e.key === 'ArrowRight' || e.key === 'PageDown' || e.key === ' ') d = 1;
    else if (e.key === 'ArrowLeft' || e.key === 'PageUp') d = -1;
    if (!d) return;
    e.preventDefault();
    step(d);
  });
}

function paged(pages, page, go, step, refit) {
  arrowKeys((d) => step(d).catch(fail));
  if (refit) onResize(refit);
  return {
    get pages() {
      return pages();
    },
    get page() {
      return page();
    },
    go(n) {
      const last = pages() - 1;
      return go(Math.max(0, Math.min(last, n)));
    },
    step(d) {
      return go(Math.max(0, Math.min(pages() - 1, page() + d)));
    },
  };
}

async function showPdf(bytes) {
  const lib = await import('./assets/pdfjs/pdf.mjs');
  lib.GlobalWorkerOptions.workerSrc = at('./assets/pdfjs/pdf.worker.mjs');
  const doc = await lib
    .getDocument({
      data: bytes,
      cMapUrl: at('./assets/pdfjs/cmaps/'),
      cMapPacked: true,
      standardFontDataUrl: at('./assets/pdfjs/standard_fonts/'),
      wasmUrl: at('./assets/pdfjs/wasm/'),
      isEvalSupported: false,
    })
    .promise;
  const canvas = document.createElement('canvas');
  host.appendChild(canvas);
  const ctx = canvas.getContext('2d');
  let current = 0;
  let task = null;
  let turn = 0;
  const draw = async () => {
    const mine = ++turn;
    if (task) task.cancel();
    const page = await doc.getPage(current + 1);
    if (mine !== turn) return;
    const base = page.getViewport({ scale: 1 });
    const fit = Math.min((host.clientWidth - 32) / base.width, (host.clientHeight - 32) / base.height);
    const ratio = dpr();
    const viewport = page.getViewport({ scale: Math.max(0.05, fit) });
    canvas.width = Math.floor(viewport.width * ratio);
    canvas.height = Math.floor(viewport.height * ratio);
    canvas.style.width = Math.floor(viewport.width) + 'px';
    canvas.style.height = Math.floor(viewport.height) + 'px';
    ctx.fillStyle = '#fff';
    ctx.fillRect(0, 0, canvas.width, canvas.height);
    const running = page.render({ canvasContext: ctx, viewport, transform: ratio !== 1 ? [ratio, 0, 0, ratio, 0, 0] : undefined });
    task = running;
    try {
      await running.promise;
    } catch (e) {
      if (mine === turn) throw e;
      return;
    }
    if (mine === turn) say('page', { page: current });
  };
  await draw();
  return paged(() => doc.numPages, () => current, (n) => ((current = n), draw()), (n) => ((current = n), draw()), draw);
}

async function showDocx(buffer) {
  const m = await import('./assets/ooxml/docx.mjs');
  host.className = 'pages';
  const v = new m.DocxScrollViewer(host, {
    enableHyperlinks: false,
    refitOnResize: true,
    background: 'transparent',
    pageShadow: getComputedStyle(document.documentElement).getPropertyValue('--paper-shadow').trim() || undefined,
    onVisiblePageChange: (top) => say('page', { page: top }),
    onError: fail,
  });
  await v.load(buffer);
  await v.fitWidth();
  onResize(() => v.relayout());
  const jump = async (n) => {
    v.scrollToPage(n);
    say('page', { page: n });
  };
  return paged(() => v.pageCount, () => v.topVisiblePage, jump, jump);
}

async function showPptx(buffer) {
  const m = await import('./assets/ooxml/pptx.mjs');
  const canvas = document.createElement('canvas');
  host.appendChild(canvas);
  const v = new m.PptxViewer(canvas, { enableHyperlinks: false, onSlideChange: (i) => say('page', { page: i }), onError: fail });
  await v.load(buffer);
  await v.fitPage();
  const go = (n) => v.goToSlide(n);
  return paged(() => v.slideCount, () => v.slideIndex, go, (n) => (n > v.slideIndex ? v.nextSlide() : v.prevSlide()), () => v.fitPage());
}

async function showXlsx(buffer) {
  const m = await import('./assets/ooxml/xlsx.mjs');
  host.className = 'sheet';
  const v = new m.XlsxViewer(host, {});
  await v.load(buffer);
  return {};
}

function cellOf(tag, text) {
  const el = document.createElement(tag);
  el.textContent = text;
  el.title = text;
  return el;
}

async function showCsv(text) {
  const sheet = JSON.parse(text);
  const shown = sheet.rows.length;
  if (!sheet.header.length && !shown) {
    note.textContent = 'This file is empty.';
    say('rows', { shown: 0, total: 0 });
    return { empty: true };
  }
  host.className = 'table';
  const table = document.createElement('table');
  const head = document.createElement('thead');
  const header = document.createElement('tr');
  sheet.header.forEach((text) => header.appendChild(cellOf('th', text)));
  head.appendChild(header);
  const body = document.createElement('tbody');
  sheet.rows.forEach((row) => {
    const tr = document.createElement('tr');
    row.forEach((text) => tr.appendChild(cellOf('td', text)));
    body.appendChild(tr);
  });
  table.append(head, body);
  host.appendChild(table);
  say('rows', { shown, total: sheet.total });
  return {};
}

function showSvg() {
  host.className = '';
  const img = new Image();
  host.appendChild(img);
  img.onload = () => say('page', { page: 0 });
  img.onerror = () => fail(new Error('the image could not be decoded'));
  img.src = 'file';
  return {};
}

async function showModel(bytes, ext) {
  const THREE = await import('./assets/three/three.module.js');
  const { OrbitControls } = await import('./assets/three/examples/jsm/controls/OrbitControls.js');
  host.className = 'three';
  let renderer;
  try {
    renderer = new THREE.WebGLRenderer({ antialias: true, alpha: true });
  } catch (e) {
    throw new Error('WebGL is not available on this machine');
  }
  renderer.setPixelRatio(dpr());
  renderer.setSize(host.clientWidth || 1, host.clientHeight || 1);
  host.appendChild(renderer.domElement);
  const scene = new THREE.Scene();
  const camera = new THREE.PerspectiveCamera(40, (host.clientWidth || 1) / (host.clientHeight || 1), 0.01, 1000);
  const controls = new OrbitControls(camera, renderer.domElement);
  controls.enableDamping = true;
  controls.dampingFactor = 0.08;
  scene.add(new THREE.HemisphereLight(0xffffff, 0x6b6b70, 1.4));
  const sun = new THREE.DirectionalLight(0xffffff, 1.6);
  sun.position.set(1, 1.3, 1);
  scene.add(sun);
  const root = new THREE.Group();
  scene.add(root);
  const grey = () => new THREE.MeshStandardMaterial({ color: 0xb9bcc2, metalness: 0.15, roughness: 0.65 });
  if (ext === 'stl') {
    const { STLLoader } = await import('./assets/three/examples/jsm/loaders/STLLoader.js');
    const geometry = new STLLoader().parse(bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength));
    if (!geometry.attributes.normal) geometry.computeVertexNormals();
    root.add(new THREE.Mesh(geometry, grey()));
  } else if (ext === 'obj') {
    const { OBJLoader } = await import('./assets/three/examples/jsm/loaders/OBJLoader.js');
    root.add(new OBJLoader().parse(new TextDecoder().decode(bytes)));
  } else if (ext === '3mf') {
    const { ThreeMFLoader } = await import('./assets/three/examples/jsm/loaders/3MFLoader.js');
    root.add(new ThreeMFLoader().parse(bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength)));
  } else {
    const { GLTFLoader } = await import('./assets/three/examples/jsm/loaders/GLTFLoader.js');
    await new Promise((ok, no) =>
      new GLTFLoader().parse(
        bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength),
        '',
        (gltf) => {
          root.add(gltf.scene);
          ok();
        },
        (e) => no(ext === 'gltf' && /Failed to load buffer/.test(why(e)) ? new Error('this glTF file keeps its geometry in separate files; only a self-contained .gltf or a .glb shows') : e),
      ),
    );
  }
  const box = new THREE.Box3();
  let morphed = false;
  root.traverse((o) => {
    if (o.isMesh && o.geometry.morphAttributes && o.geometry.morphAttributes.position) morphed = true;
  });
  box.setFromObject(root, morphed);
  if (box.isEmpty()) throw new Error('the model has no geometry');
  const centre = box.getCenter(new THREE.Vector3());
  const size = box.getSize(new THREE.Vector3());
  const radius = Math.max(size.x, size.y, size.z) / 2 || 1;
  root.position.sub(centre);
  camera.near = radius / 100;
  camera.far = radius * 100;
  camera.updateProjectionMatrix();
  const frame = () => {
    camera.position.set(radius * 1.6, radius * 1.2, radius * 1.6);
    controls.target.set(0, 0, 0);
    controls.update();
  };
  frame();
  controls.saveState();
  const resize = () => {
    const w = host.clientWidth || 1;
    const h = host.clientHeight || 1;
    renderer.setSize(w, h);
    camera.aspect = w / h;
    camera.updateProjectionMatrix();
  };
  new ResizeObserver(resize).observe(host);
  const loop = () => {
    requestAnimationFrame(loop);
    controls.update();
    renderer.render(scene, camera);
  };
  loop();
  const materials = () => {
    const out = [];
    root.traverse((o) => {
      if (o.isMesh) (Array.isArray(o.material) ? o.material : [o.material]).forEach((m) => out.push(m));
    });
    return out;
  };
  return {
    reset() {
      controls.reset();
    },
    wire(on) {
      materials().forEach((m) => {
        m.wireframe = on;
      });
    },
  };
}

window.sandbar = {
  async go(n) {
    if (viewer && viewer.go) await viewer.go(n);
  },
  async step(d) {
    if (viewer && viewer.step) await viewer.step(d);
  },
  reset() {
    if (viewer && viewer.reset) viewer.reset();
  },
  wire(on) {
    if (viewer && viewer.wire) viewer.wire(on);
  },
};

(async () => {
  note.hidden = false;
  note.textContent = 'Loading…';
  try {
    const response = await fetch('file');
    if (!response.ok) {
      const said = (await response.text().catch(() => '')).trim();
      throw new Error(said || 'the file could not be read (' + response.status + ')');
    }
    const buffer = await response.arrayBuffer();
    const bytes = new Uint8Array(buffer);
    if (kind === 'pdf') viewer = await showPdf(bytes);
    else if (kind === 'docx') viewer = await showDocx(buffer);
    else if (kind === 'pptx') viewer = await showPptx(buffer);
    else if (kind === 'xlsx') viewer = await showXlsx(buffer);
    else if (kind === 'csv') viewer = await showCsv(new TextDecoder().decode(bytes));
    else if (kind === 'svg') viewer = await showSvg();
    else if (kind === 'stl' || kind === 'obj' || kind === '3mf' || kind === 'glb' || kind === 'gltf') viewer = await showModel(bytes, kind);
    else throw new Error('unknown kind ' + kind);
    note.hidden = !(viewer && viewer.empty);
    say('ready', { pages: viewer.pages || 1, page: viewer.page || 0 });
  } catch (e) {
    fail(e);
  }
})();

window.addEventListener('unhandledrejection', (e) => {
  if (!viewer) fail(e.reason);
});
window.addEventListener('error', (e) => {
  if (!viewer) fail(e.message);
});
