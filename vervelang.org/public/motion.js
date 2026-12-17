// A trefoil swept with a twisting elliptical cross-section. Sample its surface
// into tracer particles and accumulate light in screen space.
const canvas = document.querySelector('#knot')
const ctx = canvas.getContext('2d', { alpha: false })
const button = document.querySelector('#motion')
const reduce = matchMedia('(prefers-reduced-motion: reduce)')
const tau = Math.PI * 2
let seed = 135
const rand = () =>
  (seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0) / 4294967296
const points = []
function spine(t) {
  return [
    Math.sin(t) + 2 * Math.sin(2 * t),
    Math.cos(t) - 2 * Math.cos(2 * t),
    -1.23 * Math.sin(3 * t),
  ]
}
function sample(t, u, r, brightness) {
  const [x, y, z] = spine(t)
  const dx = Math.cos(t) + 4 * Math.cos(2 * t)
  const dy = -Math.sin(t) + 4 * Math.sin(2 * t)
  const dz = -3.69 * Math.cos(3 * t)
  const norm = Math.hypot(dx, dy)
  const length = Math.hypot(norm, dz)
  const twist = 2 * t + 0.4 * Math.sin(3 * t)
  const a = Math.cos(u) * 0.86 * r,
    b = Math.sin(u) * 0.53 * r
  const across = a * Math.cos(twist) - b * Math.sin(twist)
  const up = a * Math.sin(twist) + b * Math.cos(twist)
  points.push(
    x + (dy * across - (dx * dz * up) / length) / norm,
    y - (dx * across + (dy * dz * up) / length) / norm,
    z + (norm * up) / length,
    brightness,
    t,
  )
}
for (let row = 0; row < 94; row++) {
  const u = (tau * row) / 94
  const intensity = 0.42 + rand() * 0.65
  for (let i = 0; i < 1120; i++) {
    const t = (tau * (i + row * 0.18)) / 1120
    sample(t, u + 2 * t, 1, intensity * (0.68 + rand() * 0.4))
  }
}
// Bright filaments and free particles soften the outer edge.
for (let row = 0; row < 22; row++) {
  const u = rand() * tau,
    r = 1 + rand() * 0.2
  for (let i = 0; i < 2240; i++) {
    const t = (tau * i) / 2240
    sample(t, u + 2 * t, r, 0.27)
  }
}
for (let i = 0; i < 23000; i++)
  sample(rand() * tau, rand() * tau, 1 + rand() ** 3 * 1.8, rand() ** 2 * 1.2)
const cloud = new Float32Array(points)
points.length = 0
let w, h, img, light, ratio
let pitch = -0.13,
  yaw = 0.06,
  roll = -0.94,
  clock = 0
let running = !reduce.matches,
  visible = true,
  dragging = false,
  raf,
  last = 0
const palette = new Uint8ClampedArray(4096 * 3)
for (let i = 0; i < 4096; i++) {
  const v = i / 106
  palette[3 * i] = 255 * (1 - Math.exp(-v))
  palette[3 * i + 1] = 244 * (1 - Math.exp(-0.185 * v))
  palette[3 * i + 2] = 214 * (1 - Math.exp(-0.058 * v))
}
function draw() {
  const p = cloud,
    l = light
  l.fill(0)
  const ax = pitch + 0.22 * Math.sin(clock * 0.42),
    ay = yaw + 0.26 * Math.sin(clock * 0.33)
  const az = roll + 0.08 * Math.sin(clock * 0.41)
  const cx = Math.cos(ax),
    sx = Math.sin(ax),
    cy = Math.cos(ay),
    sy = Math.sin(ay),
    cz = Math.cos(az),
    sz = Math.sin(az)
  const scale = Math.min(w, h) * 0.113
  const pulse = clock * 1.35
  const power = ratio ** 1.75 * 270 * Math.min(1.15, (w / 1024) ** 1.5)
  for (let i = 0; i < p.length; i += 5) {
    const a = p[i],
      b = p[i + 1],
      c = p[i + 2]
    const x = a * cy + c * sy,
      nz = c * cy - a * sy
    const y = b * cx - nz * sx,
      z = b * sx + nz * cx
    const s = (scale * 15) / (15 - z)
    const xx = (x * cz - y * sz) * s + w * 0.485,
      yy = (y * cz + x * sz) * s + h * 0.493
    const ix = xx | 0,
      iy = yy | 0
    if (ix < 0 || iy < 0 || ix >= w - 1 || iy >= h - 1) continue
    const dx = xx - ix,
      dy = yy - iy,
      j = iy * w + ix
    const wave = Math.cos(p[i + 4] * 3 - pulse)
    const v =
      p[i + 3] * power * Math.max(0.08, 1 + z * 0.55) * (0.95 + 0.55 * wave)
    l[j] += v * (1 - dx) * (1 - dy)
    l[j + 1] += v * dx * (1 - dy)
    l[j + w] += v * (1 - dx) * dy
    l[j + w + 1] += v * dx * dy
  }
  const pixels = img.data
  for (let i = 0; i < l.length; i++) {
    const k = Math.min(4095, l[i] | 0) * 3,
      j = i * 4
    pixels[j] = palette[k]
    pixels[j + 1] = palette[k + 1]
    pixels[j + 2] = palette[k + 2]
  }
  ctx.putImageData(img, 0, 0)
}
function resize() {
  const { width, height } = canvas.getBoundingClientRect()
  if (!width || !height) return
  ratio = Math.min(
    2,
    Math.max(1.25, devicePixelRatio),
    1250 / Math.max(width, height),
  )
  w = canvas.width = Math.round(width * ratio)
  h = canvas.height = Math.round(height * ratio)
  img = ctx.createImageData(w, h)
  light = new Float32Array(w * h)
  img.data.fill(255)
  draw()
}
function animate(t) {
  if (t - last > 32) {
    clock += Math.min(0.08, (t - last) / 1000)
    last = t
    draw()
  }
  raf = requestAnimationFrame(animate)
}
function sync() {
  cancelAnimationFrame(raf)
  if (running && visible && !dragging && !document.hidden)
    raf = requestAnimationFrame(animate)
  button.setAttribute(
    'aria-label',
    running ? 'Pause animation' : 'Play animation',
  )
  button.querySelector('use').setAttribute('href', running ? '#pause' : '#play')
}
canvas.addEventListener('pointerdown', (e) => {
  dragging = true
  canvas.setPointerCapture(e.pointerId)
  sync()
})
canvas.addEventListener('pointermove', (e) => {
  if (!dragging || !canvas.hasPointerCapture(e.pointerId)) return
  yaw += e.movementX * 0.009
  pitch -= e.movementY * 0.009
  draw()
})
canvas.addEventListener('lostpointercapture', () => {
  dragging = false
  sync()
})
canvas.addEventListener('keydown', (e) => {
  if (!['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'].includes(e.key))
    return
  e.preventDefault()
  yaw += e.key === 'ArrowLeft' ? -0.18 : e.key === 'ArrowRight' ? 0.18 : 0
  pitch += e.key === 'ArrowUp' ? 0.18 : e.key === 'ArrowDown' ? -0.18 : 0
  draw()
})
button.addEventListener('click', () => {
  running = !running
  sync()
})
document.addEventListener('visibilitychange', sync)
reduce.addEventListener('change', () => {
  running = !reduce.matches
  sync()
})
resize()
new ResizeObserver(resize).observe(canvas)
new IntersectionObserver(([entry]) => {
  visible = entry.isIntersecting
  sync()
}).observe(canvas)
sync()
