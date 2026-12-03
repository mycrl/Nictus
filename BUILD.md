# Building Nictus on Windows

Nictus currently targets Windows x64. A complete build produces:

- the Rust node and router;
- the browser renderer and WebAssembly gateway;
- the shared native runtime libraries.

The first build is large because WebRTC, FFmpeg, libplacebo, and their
dependencies are prepared under `third_party/`.

## Requirements

### System

- Windows 10 or Windows 11, x64.
- At least 40 GB of free disk space. More is recommended for WebRTC build
  artifacts and Rust targets.
- 16 GB of RAM recommended for the WebRTC build.
- A stable network connection to GitHub, Chromium source mirrors, NuGet, and
  the FFmpeg release host.
- Windows long-path support enabled.

### Required software

| Software                                            | Purpose                                                                |
| --------------------------------------------------- | ---------------------------------------------------------------------- |
| Git for Windows                                     | Sources, WebRTC `depot_tools`, libplacebo, and vcpkg                   |
| Visual Studio with **Desktop development with C++** | MSVC x64 compiler, Windows SDK, MSBuild, native headers, and libraries |
| Rust stable MSVC toolchain                          | Rust applications, native SDK, and WebAssembly gateway                 |
| `wasm32-unknown-unknown` Rust target                | Browser gateway WebAssembly                                            |
| Node.js 22 or newer                                 | Build orchestration and browser tooling                                |
| Yarn 1.22                                           | Workspace installation and renderer builds                             |
| Python 3                                            | WebRTC tooling and Meson                                               |
| LLVM with `clang-cl.exe`                            | libplacebo and native C++ dependencies                                 |
| Ninja                                               | libplacebo build backend                                               |
| Meson                                               | libplacebo build system                                                |
| Windows SDK                                         | Windows APIs and native libraries                                      |

The build script can clone vcpkg, `depot_tools`, and libplacebo automatically.
It can also install the `wasm-bindgen-cli` Cargo tool if it is not already
available.

### Runtime requirement for USB input

When browser input is enabled, the
[usbip-win2](https://github.com/vadimgrn/usbip-win2) client and its signed UDE
driver are required. Enable input in `node.toml`:

```toml
[input]
enabled = true
```

Nictus starts a loopback USB/IP server and connects it with `usbip.exe`.
`USBIP_EXE` can override the executable path. The default discovery paths are:

```text
C:\Program Files\USBip\usbip.exe
C:\Program Files (x86)\USBip\usbip.exe
```

Disable input when usbip-win2 is unavailable.

## Install the toolchain

The following commands are examples. Install paths may differ, but the required
executables must be available through `PATH`, Visual Studio, or the supported
environment variables.

### 1. Install Visual Studio C++ tools

In Visual Studio Installer, install:

- **Desktop development with C++**
- MSVC x64 build tools
- Windows 10/11 SDK
- C++ CMake tools may remain installed, but CMake is not used by
  `build.js`.

### 2. Install Rust

```powershell
rustup default stable-msvc
rustup target add wasm32-unknown-unknown
```

### 3. Install Node.js and Yarn

Install Node.js 22 or newer, then:

```powershell
npm install --global yarn@1.22.22
node --version
yarn --version
```

### 4. Install Python, Meson, Ninja, and LLVM

Install Python 3 and LLVM, then make sure these commands resolve:

```powershell
python --version
meson --version
ninja --version
clang-cl.exe --version
```

If Meson is missing:

```powershell
python -m pip install --upgrade pip meson
```

The build script searches for `clang-cl.exe` in:

1. `CLANG_CL`;
2. `C:\Program Files\LLVM\bin`;
3. `D:\Program Files\LLVM\bin`.

Set `CLANG_CL` when LLVM is installed elsewhere:

```powershell
$env:CLANG_CL = "C:\Tools\LLVM\bin\clang-cl.exe"
```

### 5. Optional environment variables

The build script also recognizes:

```powershell
$env:VCPKG_ROOT = "C:\vcpkg"
$env:MSBUILD = "C:\Program Files\Microsoft Visual Studio\18\Community\MSBuild\Current\Bin\amd64\MSBuild.exe"
$env:CARGO_HOME = "D:\cargo-home"
```

These are optional when the tools are discoverable through their normal
installation paths.

## Clone the repository

```powershell
git clone https://github.com/mycrl/Nictus.git
cd Nictus
git config core.longpaths true
```

## Prepare dependencies

Run the setup phase once. It installs JavaScript dependencies and prepares
WebRTC, FFmpeg, vcpkg, and libplacebo:

```powershell
yarn setup
```

Equivalent command:

```powershell
node build.js setup
```

This step is network-intensive and can take a long time. Subsequent builds
reuse prepared dependencies under `third_party/`.

## Build everything

```powershell
yarn build
```

Equivalent command:

```powershell
node build.js build
```

## Build output

The complete distribution is written to `dist/`:

```text
dist/
  node/
  router/
  renderer/
  lib/
  manifest.json
```

## Common build options

```powershell
# Release build, the default
node build.js build

# Debug Rust artifacts
node build.js build --debug

# Reuse installed JavaScript dependencies
node build.js build --skip-install

# Reuse an existing browser build
node build.js build --skip-browser

# Skip native/Rust host rebuilds
node build.js build --skip-native --skip-rust

# Clean generated distribution and native IDE build output
node build.js build --clean
```

`--clean` does not delete the prepared `third_party/` dependencies.

## Verification

Run scoped checks after changing the corresponding components:

```powershell
cargo clippy -p nictus-hal -p nictus-convert -p nictus-codec `
  -p nictus-capture -p nictus-input -p nictus-streaming -p nictus -p nictus-node `
  --all-targets -- -D warnings

yarn workspace @nictus/sdk typecheck
yarn build:renderer
```

Runtime capture, audio, browser, and USB/IP attachment checks require a real
interactive Windows session and are not performed by the build.

## Troubleshooting

### `clang-cl.exe` was not found

Add LLVM's `bin` directory to `PATH` or set `CLANG_CL` explicitly.

### Ninja or Meson was not found

Confirm both commands work in the same PowerShell environment used for the
build. Restart the terminal after changing `PATH`.

### WebRTC or FFmpeg preparation failed

Check network access and rerun:

```powershell
node build.js setup
```

### `usbip.exe` was not found

Install usbip-win2, add its application directory to `PATH`, or configure:

```powershell
$env:USBIP_EXE = "C:\Program Files\USBip\usbip.exe"
```

### USB/IP attach fails

Confirm usbip-win2 and its UDE driver are installed, reboot after driver
installation, and run the node with the privileges required by `usbip.exe`.

### Staging fails because a file under `dist/node` is in use

Stop any running `node.exe` copied into `dist/node`, then rerun the build.
