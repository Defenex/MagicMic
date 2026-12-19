# MagicMic

MagicMic is a lightweight, beginner-friendly Windows desktop app built in **Rust + GPUI** for real-time microphone cleanup and voice shaping. Pick your mic, run a quick guided calibration, compare raw vs. processed audio live, and send a clean, balanced voice to Discord, Zoom, OBS, or games—with zero audio-engineering background required.

---

## Features

- **Real-Time 48 kHz Voice DSP Chain**
  - `High-Pass Filter → AI Noise & Room Echo Removal → Noise Gate / Expander → 5-Band Voice EQ → De-Esser → Voice Compressor → Brickwall Limiter`
  - Lock-free, low-latency 48 kHz / 480-sample processing pipeline over native Windows WASAPI with automatic sample-rate conversion (44.1 / 48 / 88.2 / 96 / 192 kHz)
  - Zero per-frame heap allocations on the audio thread
- **Pluggable AI Noise & Room Echo Reduction**
  - **NVIDIA Maxine RTX (Broadcast engine):** Dynamically loads `NVAudioEffects.dll` on RTX 20/30/40/50 GPUs for hardware-accelerated denoising and room echo removal (dereverb)
  - **DeepFilterNet3 CPU fallback:** Built-in pure-Rust 48 kHz neural noise suppression works out of the box on non-RTX GPUs (or when the NVIDIA SDK isn't installed) using phase-coherent STFT attenuation control
  - One-click engine switching (`Auto`, `NVIDIA Maxine RTX`, `DeepFilterNet CPU`) directly from the top status pill, Noise card, or Settings
- **Hardware Baseline Catalog**
  - Built-in searchable database of **~40 popular microphones** (Dynamic XLR, Condenser XLR, USB, Headset, Laptop/Webcam) plus **4 fallback archetypes**
  - Automatic USB microphone matching from Windows endpoint names
  - Connection & interface selector with real-world examples (**USB Direct**, **3.5mm PC Jack**, **Budget XLR**, **Clean Desktop / Pro XLR**—e.g. Audient EVO 4, Scarlett 4th Gen, MOTU M2, Wave XLR—plus an **Inline Preamp / Cloudlifter** toggle)
- **Streamlined 3-Step Guided Setup**
  1. **Hardware** — Choose your mic/archetype and interface to load a tailored starting baseline
  2. **Capture**
     - *Gain Check* tuned for everyday Discord/VoIP headroom (`-36` to `-14 dBFS` RMS target)
     - *4s Room Silence* measuring ambient floor, AC hum, sub-100 Hz rumble, and high-frequency hiss
     - *Optional Mini Type-Racer Keyboard Test* capturing keystroke click levels so your noise gate stays closed while typing
     - *Speech Phrase* measuring active level, quiet syllables, boominess, spectral tilt, and sibilance
  3. **Review & Apply** — Instant **Raw Mic (`1`) vs. Processed Voice (`2`)** looped playback (time-aligned and click-free), auto-calculated summary, and an optional **Fine-Tune Individual Effects (Advanced)** sub-flow with per-stage `Unfiltered / Before / After` comparison and an A/B EQ taste helper
- **Day-to-Day Dashboard & Tray Utility**
  - Simple perceptual sliders (Background Noise, Room Echo, Sensitivity, Warmth, Clarity, Brightness, Sibilance, Voice Evenness, Output Level) with collapsible **Advanced ▾** drawers for raw Hz/dB/Q/Ratio/Attack/Release controls and a live 20 Hz–20 kHz EQ curve
  - Live-preview **Save / Revert**, **Reset to Setup**, and **Reset to Baseline** controls, plus an unsaved-changes prompt on close/quit
  - Close-to-tray background mode (drops UI GPU draw to 0% while keeping audio running), single-instance guard, and **Start with Windows** (`--minimized`) toggle

---

## Installation & Setup

### 1. Run MagicMic
Launch `magicmic-app.exe` on Windows 10/11 (64-bit). Your active settings and calibrated setup snapshot are stored locally at:

```text
%APPDATA%\MagicMic\profile.toml
```

*(Note: Audition mode and Guided Setup work immediately even before installing the drivers below.)*

---

### 2. Virtual Audio Cable Driver (Required to Route to Discord / Zoom / OBS)

MagicMic outputs processed audio to a virtual microphone device so other Windows apps can select it.

1. Download and install the free **VB-Audio Virtual Cable**:
   - **[https://vb-audio.com/Cable/](https://vb-audio.com/Cable/)**
2. Extract the archive, right-click **`VBCABLE_Setup_x64.exe`**, choose **Run as administrator**, click **Install Driver**, and reboot if prompted.
3. In MagicMic, click **Re-scan Devices** (or restart MagicMic) and set **OUT** to **`CABLE Input (VB-Audio Virtual Cable)`**.
4. In **Discord, OBS, Zoom, or Windows Sound Settings**, select **`CABLE Output (VB-Audio Virtual Cable)`** as your microphone input device.

---

### 3. NVIDIA Maxine Audio Effects SDK (Optional — RTX GPUs Only)

MagicMic runs **DeepFilterNet3 on CPU** automatically out of the box. If you have an **NVIDIA GeForce RTX 20 / 30 / 40 / 50 series** (or RTX Workstation) GPU, you can install the free NVIDIA Audio Effects Redistributable to enable the exact engine behind NVIDIA Broadcast (GPU denoising + room echo removal).

#### Option A — Official Redistributable Installer (Recommended)
1. Open the **[NVIDIA Broadcast SDK Download Resources](https://www.nvidia.com/en-us/geforce/broadcasting/broadcast-sdk/resources/)** page.
2. Under **Audio Effects**, download the redistributable package matching your RTX GPU series (RTX 20 / 30 / 40 / 50).
3. Run the installer. By default, it installs to:
   ```text
   C:\Program Files\NVIDIA Corporation\NVIDIA Audio Effects SDK\
   ```
4. Restart MagicMic. The top AI status pill should automatically switch to **`AI: NVIDIA Maxine`**.

#### Option B — Manual / Portable SDK Layout
- **SDK Binaries & Models:** [NVIDIA NGC — Windows Audio Effects SDK](https://catalog.ngc.nvidia.com/orgs/nvidia/teams/maxine/collections/windows-audio-effects-sdk)
- **Developer Docs & Samples:** [NVIDIA-Maxine / Maxine-AFX-SDK (GitHub)](https://github.com/NVIDIA-Maxine/Maxine-AFX-SDK)

MagicMic searches for `NVAudioEffects.dll` in this order:
1. `<folder containing magicmic-app.exe>\libs\nvafx\NVAudioEffects.dll` (or `.\libs\nvafx\NVAudioEffects.dll`)
2. `%AFX_SDK_ROOT%\NVAudioEffects.dll` or `%AFX_SDK_ROOT%\bin\NVAudioEffects.dll`
3. `C:\Program Files\NVIDIA Corporation\NVIDIA Audio Effects SDK\NVAudioEffects.dll` (or `...\bin\NVAudioEffects.dll`)

> **Notes:**
> - Keep all companion NVIDIA runtime DLLs (`cudart*.dll`, `cudnn*.dll`, `nvinfer*.dll`, etc.) in the same directory as `NVAudioEffects.dll`.
> - MagicMic automatically scans both `models\` and `features\<effect>\` subfolders for `denoiser_48k.trtpkg`, `dereverb_48k.trtpkg`, and `dereverb_denoiser_48k.trtpkg`.
> - If `NVAudioEffects.dll` is found but fails to initialize, click the AI status pill in MagicMic to view the exact load error while it safely falls back to DeepFilterNet3 CPU.

---

## Building From Source (Windows)

### Prerequisites
- **Rust** (stable `x86_64-pc-windows-msvc` via [rustup](https://rustup.rs/))
- **Visual Studio 2022 Build Tools** with the *Desktop development with C++* workload and Windows 10/11 SDK
- **CMake** (3.x+ / 4.x+) on `PATH`

### Build & Test
```powershell
# Run all unit & synthetic-signal DSP/calibration/audio/UI tests
cargo test --workspace

# Build optimized release binary
cargo build --release -p magicmic-app
```

The compiled executable is written to:

```text
target\release\magicmic-app.exe
```

### Workspace Layout
- `crates/magicmic-core` — Dual-layer DSP parameter model, ~40-mic hardware catalog, profile persistence, and atomic telemetry
- `crates/magicmic-dsp` — 48 kHz voice DSP chain, NVIDIA Maxine dynamic loader, DeepFilterNet3 CPU engine, and crossfaded audition player
- `crates/magicmic-calibration` — Gain check, room silence FFT analyzer, typing click analyzer, speech analyzer, and baseline solver
- `crates/magicmic-audio` — Windows WASAPI capture/render engine, `rubato` resampling, VB-Cable detection, and `AudioOutputSink` abstraction
- `crates/magicmic-app` — Pure Rust + GPUI dark studio UI, Guided Setup wizard, system tray integration, and Windows auto-start helper

---

## License

Licensed under the [MIT License](LICENSE).
