// English copy and relative costs are presentation metadata. Values, ranges,
// hardware gates and defaults always come from the native definitions.
export interface SettingCopy {
  label: string
  description?: string
  impact?: Partial<Record<'GPU' | 'VRAM' | 'CPU' | 'Latency', number>>
  tag?: string
}

export const settingCopy: Record<string, SettingCopy> = {
  graphicsPreset: {
    label: 'Graphics Quality Preset',
    description:
      'Hardware-gated tiers: higher tiers unlock with your VRAM and RAM and hold the graphics settings. Override unlocks every tier and setting.',
  },
  preset: {
    label: 'Quality preset',
    description:
      'Sets upscaling, frame generation, texture quality, draw distance, and crowd and traffic density. Resets LOD. Changing any of these except frame generation shows Custom.',
  },
  console: {
    label: 'Console quality',
    description: 'The console version the game’s graphics start from. Series X adds detail over Series S.',
    impact: { GPU: 2, VRAM: 3 },
  },
  upscaler: {
    label: 'Upscaling',
    description:
      'Renders below your display resolution and rebuilds a sharp image from it. Auto picks the best method for your GPU. TAAU is the game’s own upscaler.',
    impact: { GPU: 2 },
  },
  fsr_version: {
    label: 'FSR version',
    description: 'Which AMD FSR runs: FSR 4 or FSR 3.1. Auto uses FSR 4 on RX 9000 cards and FSR 3.1 on older cards.',
  },
  upscaler_mode: {
    label: 'Upscaling mode',
    description:
      'Lower modes render fewer pixels for higher frame rates. DLAA renders at full resolution for the sharpest image.',
    impact: { GPU: 3, VRAM: 1 },
  },
  upscaler_sharpening: {
    label: 'Sharpness',
    description: 'Raise for crisper detail. Too high adds bright halos around edges.',
  },
  ray_reconstruction: {
    label: 'Ray Reconstruction',
    description:
      'Replaces the game’s denoisers with an AI model, giving cleaner and more stable ray-traced reflections and shadows.',
    impact: { GPU: 2, VRAM: 2 },
    tag: 'Beta',
  },
  frame_generation: {
    label: 'Frame generation',
    description:
      'Inserts generated frames between rendered ones for smoother motion. It adds some input latency, so turn it on only when the game already runs at 40 FPS or more.',
    impact: { GPU: 1, VRAM: 2, Latency: 2 },
  },
  frame_generator: {
    label: 'Frame generation type',
    description:
      'Which technology generates the frames. DLSS needs an RTX GPU. FSR and XeSS run on most GPUs.',
  },
  hud_outside_generation: {
    label: 'Keep the HUD out of generated frames',
    description:
      'On, only the game is generated: the map, icons and text stay sharp, without trails, and move with the game’s own frames. Off, the HUD is generated too: it moves more smoothly but can blur and bend. Used by XeSS. FSR and DLSS always keep the HUD out.',
  },
  useMfgUnlocker: {
    label: 'Unlock frame generation',
    description:
      'Enables DLSS Frame Generation on RTX 20 and 30 series, and 3× and 4× on RTX 40 series. RTX 50 series doesn’t need it. On RTX 20 and 30 series it loads with the game, so you can turn on DLSS Frame Generation in F10 without a restart. If openNR (DLSS 5) is on, it loads only when DLSS Frame Generation is already selected. Otherwise, switching to DLSS Frame Generation needs a restart.',
  },
  reflex: {
    label: 'NVIDIA Reflex',
    description:
      'Reduces input latency by keeping the CPU from queuing frames ahead of the GPU. Boost also holds GPU clocks high, at the cost of more power.',
    impact: { Latency: 3 },
  },
  anti_lag: {
    label: 'AMD Anti-Lag 2',
    description: 'The Radeon driver starts each game tick as late as the card can take its frame, so input shows sooner. Radeon, Adrenalin 24 or newer.',
    impact: { Latency: 3 },
  },
  frame_warp: {
    label: 'Reflex Frame Warp',
    description:
      'Shifts each frame to your latest mouse movement just before it reaches the screen, so the camera responds faster. The edges of the screen may stretch.',
    impact: { Latency: 3 },
    tag: 'Beta',
  },
  texture_detail: {
    label: 'Texture quality',
    description: 'Lower this if you run out of VRAM. Each step halves texture resolution.',
    impact: { VRAM: 3 },
  },
  anisotropic_filtering: {
    label: 'Anisotropic filtering',
    description: 'Keeps roads, ground and walls sharp when you see them at a flat angle. 16× is the sharpest. The next start after a change takes longer.',
    impact: { GPU: 1 },
  },
  draw_scale: {
    label: 'Draw distance',
    description:
      'How far away the game draws detailed objects. Lowering it raises the frame rate, most in the city.',
    impact: { CPU: 3, GPU: 2 },
  },
  crowd_density: {
    label: 'Pedestrian density',
    description: 'Fewer pedestrians reduce CPU load in busy areas.',
    impact: { CPU: 2 },
  },
  traffic_density: {
    label: 'Traffic density',
    description: 'Fewer vehicles reduce CPU load in busy areas.',
    impact: { CPU: 2 },
  },
  motion_blur: { label: 'Motion blur', impact: { GPU: 1 } },
  depth_of_field: {
    label: 'Depth of field',
    description: 'Blurs whatever is outside the camera’s focus, mostly in cutscenes.',
    impact: { GPU: 1 },
  },
  vignette: { label: 'Vignette', description: 'Darkens the corners of the screen.' },
  aim_vignette: {
    label: 'Aim and speed vignette',
    description: 'Darkens the corners while you aim or drive fast.',
  },
  dark_edges: {
    label: 'Dark screen edges',
    description: 'Darkens the borders of the image. If the edges look blocky with this off, turn it back on.',
  },
  heat_haze: { label: 'Heat haze', description: 'Shimmer above hot roads and engines.', impact: { GPU: 1 } },
  neural_rendering: {
    label: 'Neural Rendering',
    description:
      'Runs the DLSS 5 network after FSR or XeSS on RX 7000 and RX 9000 cards. Needs the NR package and a model made from your own nvngx_dlssnr.dll. On an RX 7900 XTX at 1080p it costs about 9.4 ms and 826 MB at 100%, 3.3 ms and 489 MB at 50%.',
    impact: { GPU: 3, VRAM: 3 },
    tag: 'DLSS 5',
  },
  neural_rendering_scale: {
    label: 'Neural Rendering resolution',
    description: 'Lower values raise the frame rate, with softer lighting detail.',
  },
  neural_style: {
    label: 'Neural Rendering style',
    description: 'The network\'s look: Standard, Natural (softer grade) or Cinematic (filmic grade). Changes at once, in F10 too.',
  },
  neural_intensity: {
    label: 'Neural Rendering intensity',
    description: 'How strongly the enhancement is applied: 0 none, 1 the network\'s own, 2 twice as strong.',
  },
  neural_local_structure: {
    label: 'Neural Rendering local structure',
    description: 'Fine surface detail the network adds: lower is smoother, higher is more detailed.',
  },
  neural_local_tone: {
    label: 'Neural Rendering local tone',
    description: 'Local contrast and light the network adds: lower is flatter, higher is more contrasted.',
  },
  neural_auto_mask: {
    label: 'Skin mask',
    description: 'Finds skin and treats it on its own, so faces can keep their own structure.',
  },
  neural_skin_structure: {
    label: 'Skin structure',
    description: 'Structure on skin with the skin mask on: -1 as the rest of the picture, 0 smooth, 1 most detail.',
  },
  neuralModel: {
    label: 'Neural rendering files',
    description: 'The NR package (vodka_nr.dll in the nr folder, from VODKA-RDNA\'s release) and the model, made from your own nvngx_dlssnr.dll 310.9.16 or 310.8.0. Nothing of NVIDIA\'s is downloaded.',
  },
  neuralReset: {
    label: 'Reset look',
    description: 'Style, intensity, local structure and tone, and the skin mask back to the network\'s own.',
  },
  neural_reuse: {
    label: 'Neural Rendering frame reuse',
    description: 'Frames rebuilt after each one the network runs on. More frames per second for some card memory; fast motion looks worse.',
    impact: { GPU: 2, VRAM: 1 },
  },
  display_mode: { label: 'Display mode', description: 'Alt+Enter switches between them in game.' },
  resolution: { label: 'Resolution', impact: { GPU: 3, VRAM: 2 } },
  ultrawide: {
    label: 'Ultrawide',
    description: 'Fills 21:9 and wider displays instead of adding black bars.',
  },
  vsync: {
    label: 'VSync',
    description: 'Matches frames to the display’s refresh rate to prevent tearing. Adds input latency.',
    impact: { Latency: 2 },
  },
  frame_rate: {
    label: 'Frame rate limit',
    description: 'A steady lower limit feels smoother than an unstable higher frame rate. 120 adds CPU load.',
    impact: { CPU: 2 },
  },
  gamma: { label: 'Gamma', description: 'Adjusts mid-tone brightness in SDR. Higher values look darker.' },
  hdr: { label: 'HDR', description: 'Turn on HDR in Windows display settings first.' },
  hdr_peak_brightness: {
    label: 'Peak brightness',
    description: 'Set to your display’s maximum brightness. Too high clips highlights to white.',
  },
  hdr_paper_white: { label: 'HUD brightness', description: 'Brightness of the HUD, menus and subtitles.' },
  hdr_black_level: {
    label: 'Black level',
    description: 'Lower for deeper blacks. Raise if dark areas lose detail.',
  },
  hdr_brightness: { label: 'Picture brightness', description: 'Overall picture brightness in HDR.' },
  perfOverlay: { label: 'Performance overlay' },
  overlayLanguage: {
    label: 'F10 Menu Language',
    description: 'Language of the in-game F9 and F10 overlays. Auto follows the launcher.',
  },
  panel_scale: { label: 'Performance overlay size' },
  perf_alerts: { label: 'Performance alerts' },
  panel_position: { label: 'Performance overlay position', description: 'Which corner of the screen shows F9.' },
  menu_scale: { label: 'Settings menu size', description: 'Resizes the F10 menu and its text. The menu stays centered.' },
  overlay_opacity: { label: 'Overlay opacity', description: 'Lower values show more of the game behind F9, F10 and notices. Text stays solid.' },
  hidePipelineBanner: {
    label: 'Shader progress bar',
    description: 'Shows progress while the game compiles shaders in the background.',
  },
  nativeAim: {
    label: 'Raw mouse aim',
    description: 'Aims with direct mouse input, without controller-style acceleration.',
  },
  aimSensitivity: { label: 'Aim sensitivity' },
  sensitivity: {
    label: 'Weapon wheel sensitivity',
    description: 'Camera speed in menus and the weapon wheel, and when raw mouse aim is off.',
  },
  invertY: { label: 'Invert Y axis' },
  menuMouse: { label: 'Mouse cursor in menus', description: 'Click menus and drag the map with the mouse.' },
  wheelWeaponSwitch: { label: 'Scroll wheel switches weapons' },
  keybinds: { label: 'Key bindings' },
  prompts: { label: 'Button icons', description: 'Which button icons the game shows.' },
  nativeActions: { label: 'Extra PC keys' },
  autoPadLayout: {
    label: 'Match controller layout',
    description: 'Keeps keyboard keys in step with the controller layout chosen in game.',
  },
  keyboardDriving: {
    label: 'Keyboard vehicle controls',
    description: 'PC-style controls for driving and flying. F5 toggles them in game.',
  },
  vehicleAutoCenter: {
    label: 'Vehicle camera auto-center',
    description:
      'Recenters the vehicle camera after you stop moving the mouse. Console uses the original timing. F8 toggles it in game.',
  },
  sprintMode: {
    label: 'Sprint input',
    description:
      'How the Sprint key is sent to the game. Match your in-game controller layout.',
  },
  swap_face_buttons: {
    label: 'Swap A/B and X/Y',
    description: 'Match Nintendo controller labels in the game and the F10 menu. Keyboard bindings stay unchanged.',
  },
  dsInput: {
    label: 'PlayStation controller input',
    description: 'Auto works for most controllers. Choose SDL if yours isn’t detected.',
  },
  dsTriggers: {
    label: 'Adaptive triggers',
    description: 'DualSense trigger resistance. Strong matches the PS5 version.',
  },
  dsHaptics: {
    label: 'Haptic feedback',
    description: 'Detailed DualSense vibration. Requires a USB connection.',
  },
  dsLightbar: { label: 'Light bar', description: 'Game changes the color with what happens on screen.' },
  left_stick_sensitivity: {
    label: 'Left stick sensitivity',
    description: 'Below 100% also lowers the top movement speed.',
  },
  left_stick_curve: {
    label: 'Left stick response',
    description: 'Quadratic gives finer control near the center of the stick.',
  },
  right_stick_sensitivity: {
    label: 'Right stick sensitivity',
    description: 'Below 100% also lowers the top turn speed.',
  },
  right_stick_curve: {
    label: 'Right stick response',
    description: 'Quadratic gives finer control near the center of the stick.',
  },
  gameLanguage: { label: 'Game language' },
  skipIntro: { label: 'Skip intro videos' },
  first_person: {
    label: 'First-person view',
    description: 'Plays on foot and in vehicles from first person. F7 switches views in game.',
  },
  first_person_fov: { label: 'First-person field of view' },
  weatherFix: {
    label: 'Dynamic weather fix',
    description: 'Turn on if the weather stops changing.',
    tag: 'Beta',
  },
  giFineGrid: {
    label: 'Fine-grid indirect light (GI)',
    description:
      "Low, medium and high global illumination use ultra's lighting grid, so rooms lit through windows have no blotches crawling over the walls. Costs a little GPU. Takes effect at the next start.",
  },
  waterFullRes: {
    label: 'Sharp water reflections',
    description:
      'Traces the reflections on water at full resolution instead of half, with global illumination at medium or high. Uses more GPU while water is on screen, and a little more VRAM. Takes effect at the next start.',
  },
  rain_fix: {
    label: 'Rain fix override (F10)',
    description: 'The in-game F10 override is active. Reset it to use Rain fix above.',
  },
  rainFix: {
    label: 'Rain fix',
    description:
      'Restores missing rain in free roam. Mission weather is not changed. The F10 menu can change this in game.',
    tag: 'Beta',
  },
  ultimateEdition: { label: 'Ultimate Edition', description: 'Turn on if you own it.' },
  addOnPack: { label: 'Add-on Pack', description: 'Turn on if you own it.' },
  language: { label: 'Language' },
  uiScale: { label: 'Interface size' },
  theme: { label: 'Theme' },
  autoMinimize: { label: 'While playing', description: 'The launcher comes back when you quit the game.' },
  discordPresence: {
    label: 'Discord presence',
    description: 'Shows Grand Theft Auto VI on your Discord profile, with the time played, while the game runs. Needs Discord open on the PC.',
  },
  rememberWindowState: { label: 'Remember window size' },
  desktopShortcut: {
    label: 'Desktop shortcut',
    description: 'Starts the game directly, without opening the launcher.',
  },
  version: { label: 'Version', description: 'Check for updates, or install an earlier version.' },
  gameDir: { label: 'Game', description: 'The folder with MicrosoftGame.config and the game executable it names.' },
  larpExe: { label: 'VODKA core' },
  dataDir: { label: 'Saves and settings' },
  cacheDir: { label: 'Shader cache', description: 'Compiled shaders. Keep it on a fast SSD.' },
  bindings: {
    label: 'Key bindings file',
    description: 'Optional. Leave empty to use the bindings set in Controls.',
  },
  dlssPreset: {
    label: 'DLSS preset',
    description: 'Selects the DLSS AI model. Each preset trades sharpness against stability differently.',
  },
  dlssInt8: {
    label: 'DLSS INT8 acceleration',
    description:
      'Runs DLSS faster on RTX 20 and 30 series, and enables DLSS Frame Generation there without the unlocker. Performance gains more speed, with a small loss in image quality.',
    impact: { GPU: 2 },
  },
  upscaler_sharpener: {
    label: 'Sharpening filter',
    description: 'RCAS looks most natural. CAS brings out fine detail. NIS sharpens edges hardest.',
  },
  frame_warp_reach: {
    label: 'Frame Warp reach',
    description: 'The most the camera can shift in one frame. Above 1.9° the screen edges can blur.',
  },
  scaling_mode: { label: 'Render scale', description: 'Render resolution when upscaling is TAAU.' },
  taa: { label: 'Temporal anti-aliasing', description: 'Smooths jagged edges by blending several frames.' },
  motion_blur_scale: { label: 'Motion blur strength' },
  asyncCompute: {
    label: 'Async compute',
    description:
      'Runs some GPU work in parallel for a higher frame rate. Turn off if the graphics driver crashes.',
    impact: { GPU: 2 },
  },
  subrenderWorkers: {
    label: 'Rendering threads',
    description: 'How many CPU threads prepare frames for the GPU.',
    impact: { CPU: 3 },
  },
  graphicsApi: {
    label: 'Graphics API',
    description:
      'DirectX 12 is the recommended route. Vulkan (experimental) draws through vkd3d-proton and DXVK from the vulkan folder; it prepares its own pipelines and may close the game on some AMD drivers.',
  },
  inputMode: {
    label: 'Input mode',
    description:
      'Which devices the game listens to. Keyboard and mouse only ignores controllers (no rumble). Controller only ignores the keyboard and mouse in the game; F10 and the overlay keys still work.',
  },
  prepareMode: {
    label: 'Shader preparation',
    description:
      'What Prepare Shaders does. Full also prepares the recorded pipelines and prevents the most stutter. Fast translates shaders only and stutters more.',
  },
  pipelineWorkers: {
    label: 'Shader compilation threads',
    description: 'Threads that compile pipelines while you play and prepare shaders. Auto sizes them by your CPU.',
    impact: { CPU: 2 },
  },
  cpuOptimized: {
    label: 'Zen 5 build',
    description: 'Starts vodka-znver5.exe, built for AMD Zen 5 (AVX-512), on a CPU that runs it. Logs say why it was not used.',
  },
  diagnosticMode: {
    label: 'Diagnostic Mode',
    description:
      'Captures the most debug info for a bug report: debug logs, D3D12 DRED and debug layer, stall dumps, full backtraces and crash minidumps. Lowers FPS.',
  },
  customEnv: {
    label: 'Custom Environment Variables',
    description: 'Extra variables for ZvkVI-Motor.exe. They come after the launcher\'s own, so they override them.',
  },
  lazyPipelines: {
    label: 'Compile shaders on demand',
    description: 'Starts faster, but each new area stutters the first time you see it.',
  },
  gpuCrashDiagnostics: {
    label: 'GPU crash diagnostics',
    description: 'Records extra detail for crash reports. Slightly lowers the frame rate.',
  },
  cardBudget: { label: 'VRAM limit', description: 'How much VRAM the game may use.' },
  streamBudget: {
    label: 'Texture streaming budget',
    description: 'Limits memory for streamed textures. Auto gives the best quality.',
  },
  keptMipsMb: { label: 'Texture cache', description: 'Extra VRAM reserved for textures.' },
  mipBias: {
    label: 'Texture LOD bias',
    description: 'Negative values sharpen distant textures. Too low causes shimmering.',
  },
  dstorageCacheGb: {
    label: 'DirectStorage cache size',
    description: 'Disk space for decompressed game data, which speeds up loading.',
  },
  allowTearing: {
    label: 'Allow tearing',
    description:
      'With VSync off, shows frames as soon as they’re ready for the lowest latency. Needed for G-SYNC and FreeSync.',
  },
  sync_interval: {
    label: 'Sync interval',
    description: 'With VSync on, 2 shows a new frame every second refresh. This only sets the frame rate when the limit is off.',
  },
  directional_shadow_quality: { label: 'Sun shadows' },
  global_illumination_quality: { label: 'Global illumination' },
  water_quality: { label: 'Water' },
  reflection_quality: { label: 'Reflections' },
  mirror_quality: { label: 'Mirrors' },
  particle_quality: { label: 'Particles' },
  tree_quality: { label: 'Trees' },
  grass_lod: { label: 'Grass distance' },
  lod_scale: { label: 'Object distance' },
  tex_lod_scale_global: { label: 'Texture distance' },
  texture_quality: { label: 'Engine texture quality' },
  local_shadow_quality: { label: 'Local light shadows' },
  volumetrics_quality: { label: 'Fog and light shafts' },
  experimental: {
    label: 'Engine overrides',
    description: 'Console engine settings never tested on PC. They can cause rendering errors.',
  },
  mfgUnlocker: { label: 'Frame generation unlocker DLL' },
  shaderReplace: { label: 'Shader replacements folder' },
  driverProfile: {
    label: 'NVIDIA driver profile',
    description:
      'Writes VODKA’s recommended shader settings to the NVIDIA driver. Windows asks for administrator approval.',
  },
}
