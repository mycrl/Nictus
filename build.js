import { spawnSync } from "node:child_process";
import { existsSync as existsSyncNative } from "node:fs";
import {
    copyFile,
    cp,
    mkdir,
    readFile,
    readdir,
    rename,
    rm,
    symlink,
    writeFile,
} from "node:fs/promises";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const root = path.dirname(fileURLToPath(import.meta.url));
const command = process.argv[2] ?? "build";
const args = new Set(process.argv.slice(3));
const debug = args.has("--debug");
const profile = debug ? "Debug" : "Release";
const cargoProfile = debug ? "debug" : "release";
const skipInstall = args.has("--skip-install");
const skipBrowser = args.has("--skip-browser");
const skipNative = args.has("--skip-native");
const skipRust = args.has("--skip-rust");
const clean = args.has("--clean");
const webRtcProfile = "Release";

const distRoot = path.join(root, "dist");
const appsDir = path.join(root, "apps");
const rendererDir = path.join(appsDir, "renderer");
const streamingDir = path.join(root, "crates", "streaming");
const streamingCxxDir = path.join(streamingDir, "cxx");
const streamingBuildDir = path.join(streamingCxxDir, "build");
const thirdPartyDir = path.join(root, "third_party");
const streamingThirdPartyDir = thirdPartyDir;
const depotToolsDir = path.join(streamingThirdPartyDir, "depot_tools");
const depotToolsBootstrapDir = path.join(depotToolsDir, "bootstrap");
const webRtcRoot = path.join(streamingThirdPartyDir, "webrtc");
const webRtcSourceDir = path.join(webRtcRoot, "src");
const ffmpegDir = path.join(streamingThirdPartyDir, "ffmpeg");
const convertThirdPartyDir = thirdPartyDir;
const libplaceboSourceDir = path.join(convertThirdPartyDir, "libplacebo");
const libplaceboBuildDir = path.join(convertThirdPartyDir, "libplacebo-build");
const libplaceboInstallDir = path.join(convertThirdPartyDir, "libplacebo-install");
const gatewayWasmOutput = path.join(root, "crates", "gateway", "dist");

const WEBRTC_BRANCH = "branch-heads/8037";
const WEBRTC_ARGS = {
    is_debug: false,
    is_component_build: false,
    use_lld: false,
    treat_warnings_as_errors: false,
    use_rtti: true,
    rtc_include_tests: false,
    rtc_build_examples: false,
    use_custom_libcxx: false,
    rtc_use_h264: false,
    rtc_use_h265: true,
};

const LIBPLACEBO_VERSION = "v7.387.0";
const FFMPEG_ARCHIVE = "ffmpeg-n8.1-latest-win64-lgpl-shared-8.1.zip";
const FFMPEG_URL =
    `https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/` +
    `latest/${FFMPEG_ARCHIVE}`;

if (command !== "setup" && command !== "build" && command !== "gateway") {
    fail(`unknown command "${command}"; expected setup, build, or gateway`);
}

if (clean) {
    await cleanOutputs();
}

if (command === "setup") {
    await setup();
} else if (command === "build") {
    await build();
} else {
    await phase("WebAssembly Gateway", buildGatewayWasm);
}

async function setup() {
    if (!skipInstall) {
        await phase("JavaScript dependencies", () => runYarn(["install", "--frozen-lockfile"]));
    }

    await phase("Native streaming dependencies", setupStreamingDependencies);
    await phase("Native converter dependencies", setupConvertDependencies);

    console.log("\nSetup complete.");
}

async function build() {
    if (!skipInstall && !existsSyncNative(path.join(root, "node_modules"))) {
        await phase("JavaScript dependencies", () => runYarn(["install", "--frozen-lockfile"]));
    }

    if (!skipBrowser) {
        await phase("WebAssembly Gateway", buildGatewayWasm);
        await phase("Browser application", () => runYarn(["build:browser"]));
    }

    const buildHost = !skipNative && !skipRust;
    if (buildHost) {
        await assertNativeDependencies();
    }

    if (!skipRust) {
        await phase("Rust node and router", async () => {
            const packages = ["-p", "nictus-router"];
            if (buildHost) {
                packages.push("-p", "nictus-node");
            }

            run(cargoExecutable(), ["build", "--profile", cargoProfile, ...packages], {
                env: rustEnvironment(),
            });
        });
    }

    await phase("Stage distribution", () => stageDistribution(buildHost));
    console.log(`\nArtifacts: ${distRoot}`);
}

async function buildGatewayWasm() {
    run(cargoExecutable(), [
        "build",
        "--profile",
        cargoProfile,
        "--target",
        "wasm32-unknown-unknown",
        "-p",
        "nictus-gateway",
    ]);

    let bindgen = await findExecutable("wasm-bindgen.exe", ["--version"]);
    if (!bindgen) {
        run(cargoExecutable(), ["install", "wasm-bindgen-cli", "--version", "0.2.130", "--locked"]);
        bindgen = "wasm-bindgen.exe";
    }

    const wasm = path.join(
        root,
        "target",
        "wasm32-unknown-unknown",
        cargoProfile,
        "nictus_gateway.wasm",
    );

    await mkdir(gatewayWasmOutput, { recursive: true });
    run(bindgen, ["--target", "web", "--out-dir", gatewayWasmOutput, "--out-name", "index", wasm]);
}

async function setupStreamingDependencies() {
    await ensureWebRtc();
    await ensureFfmpeg();
}

async function ensureWebRtc() {
    const outputDirectory = path.join(webRtcSourceDir, "out", webRtcProfile);
    const library = path.join(outputDirectory, "obj", "webrtc.lib");
    const buildStamp = path.join(outputDirectory, ".nictus-webrtc-build.json");
    const expectedBuild = JSON.stringify({
        branch: WEBRTC_BRANCH,
        args: WEBRTC_ARGS,
    });
    const build = existsSyncNative(buildStamp) ? await readFile(buildStamp, "utf8") : undefined;

    if (!existsSyncNative(library) || build !== expectedBuild) {
        if (!existsSyncNative(path.join(depotToolsDir, "fetch.bat"))) {
            await mkdir(streamingThirdPartyDir, { recursive: true });

            run("git", [
                "clone",
                "https://chromium.googlesource.com/chromium/tools/depot_tools.git",
                depotToolsDir,
            ]);
        }

        const environment = depotToolsEnvironment();
        if (!existsSyncNative(path.join(depotToolsDir, "python3_bin_reldir.txt"))) {
            runCmd("win_tools.bat", [], {
                cwd: depotToolsBootstrapDir,
                env: environment,
            });

            if (!existsSyncNative(path.join(depotToolsDir, "python3_bin_reldir.txt"))) {
                throw new Error(
                    "depot_tools initialization did not produce python3_bin_reldir.txt",
                );
            }
        }

        const sourceExists = existsSyncNative(path.join(webRtcSourceDir, ".git"));
        if (!sourceExists) {
            await mkdir(webRtcRoot, { recursive: true });
            runCmd("fetch.bat", ["--nohooks", "webrtc"], {
                cwd: webRtcRoot,
                env: environment,
            });
        }

        const dependenciesReady = [
            path.join(webRtcSourceDir, "third_party", "protobuf", "BUILD.gn"),
            path.join(
                webRtcSourceDir,
                "third_party",
                "rust",
                "cxx",
                "chromium_integration",
                "rust_cxx.gni",
            ),
        ].every((dependency) => existsSyncNative(dependency));
        if (!sourceExists || !dependenciesReady) {
            run("git", ["checkout", WEBRTC_BRANCH], {
                cwd: webRtcSourceDir,
                env: environment,
            });

            runCmd("gclient.bat", ["sync"], {
                cwd: webRtcSourceDir,
                env: environment,
            });
        }

        await patchWebRtcSources();

        const gnArgs = Object.entries(WEBRTC_ARGS)
            .map(([name, value]) => `${name}=${value}`)
            .join(" ");

        runCmd("gn.bat", ["gen", `out/${webRtcProfile}`, `--args=${gnArgs}`], {
            cwd: webRtcSourceDir,
            env: environment,
        });

        await setGeneratedEnvironmentVariable(outputDirectory, "VSLANG", "1033");
        await ensureWindowsSdkEnvironment(outputDirectory);

        runCmd("ninja.bat", ["-C", `out/${webRtcProfile}`], {
            cwd: webRtcSourceDir,
            env: environment,
        });

        await writeFile(buildStamp, expectedBuild);
    }

    if (!existsSyncNative(library)) {
        throw new Error(`WebRTC ${webRtcProfile} build is incomplete`);
    }

    console.log(`WebRTC ${webRtcProfile}: ${path.join(webRtcSourceDir, "out", webRtcProfile)}`);
}

async function ensureFfmpeg() {
    if (process.platform !== "win32") {
        const external = process.env.FFMPEG_DIR;
        if (!external || !(await ffmpegUsable(external))) {
            throw new Error("set FFMPEG_DIR to an existing FFmpeg shared installation");
        }

        return;
    }

    if (await ffmpegUsable(ffmpegDir)) {
        console.log(`FFmpeg: ${ffmpegDir}`);

        return;
    }

    const archive = path.join(streamingThirdPartyDir, FFMPEG_ARCHIVE);
    const partial = `${archive}.part`;
    const staging = path.join(streamingThirdPartyDir, "ffmpeg-extract");

    await mkdir(streamingThirdPartyDir, { recursive: true });

    if (existsSyncNative(archive)) {
        await rm(archive, { force: true });
    }

    if (!existsSyncNative(archive)) {
        await downloadFile(FFMPEG_URL, partial);
        await rename(partial, archive);
    }

    await removeDirectory(staging, streamingThirdPartyDir);
    await mkdir(staging, { recursive: true });
    await extractArchive(archive, staging);

    const entries = (await readdir(staging, { withFileTypes: true }))
        .filter((entry) => entry.isDirectory())
        .map((entry) => path.join(staging, entry.name));

    if (entries.length !== 1 || !(await ffmpegUsable(entries[0]))) {
        throw new Error("unexpected FFmpeg archive layout");
    }

    await removeDirectory(ffmpegDir, streamingThirdPartyDir);
    await rename(entries[0], ffmpegDir);
    await removeDirectory(staging, streamingThirdPartyDir);
    await rm(archive, { force: true });

    console.log(`FFmpeg: ${ffmpegDir}`);
}

async function setupConvertDependencies() {
    if (await libplaceboUsable()) {
        console.log(`libplacebo: ${libplaceboInstallDir}`);

        return;
    }

    const vcpkgRoot = await ensureVcpkg();
    const vcpkgInstalled = path.join(vcpkgRoot, "installed", "x64-windows");
    const vcpkgInstalledLink = path.join(convertThirdPartyDir, "vcpkg-installed");

    if (!existsSyncNative(vcpkgInstalledLink)) {
        await symlink(
            vcpkgInstalled,
            vcpkgInstalledLink,
            process.platform === "win32" ? "junction" : "dir",
        );
    }

    const libplaceboPkgConfigDir = path.join(convertThirdPartyDir, "vcpkg-pkgconfig");
    const pkgConfig = path.join(vcpkgInstalled, "tools", "pkgconf", "pkgconf.exe");
    const shadercPc = path.join(vcpkgInstalled, "lib", "pkgconfig", "shaderc.pc");
    const spirvCrossPc = path.join(vcpkgInstalled, "lib", "pkgconfig", "spirv-cross-c.pc");

    if (
        !existsSyncNative(pkgConfig) ||
        !existsSyncNative(shadercPc) ||
        !existsSyncNative(spirvCrossPc)
    ) {
        await mkdir(vcpkgRoot, { recursive: true });

        run(
            "vcpkg.exe",
            ["install", "shaderc:x64-windows", "spirv-cross:x64-windows", "--disable-metrics"],
            { env: toolEnvironment([vcpkgRoot]) },
        );
    }

    if (!existsSyncNative(path.join(libplaceboSourceDir, "meson.build"))) {
        await removeDirectory(libplaceboSourceDir, convertThirdPartyDir);

        run("git", [
            "clone",
            "--depth",
            "1",
            "--branch",
            LIBPLACEBO_VERSION,
            "https://code.videolan.org/videolan/libplacebo.git",
            libplaceboSourceDir,
        ]);
    }

    run("git", ["-C", libplaceboSourceDir, "submodule", "update", "--init", "--depth", "1"]);

    await mkdir(libplaceboPkgConfigDir, { recursive: true });
    await writeFile(
        path.join(libplaceboPkgConfigDir, "spirv-cross-c-shared.pc"),
        pkgConfigFile(
            "spirv-cross-c-shared",
            "${pcfiledir}/../vcpkg-installed",
            "SPIRV-Cross C API provided through vcpkg",
            "1.4.350.1",
            "-lspirv-cross-c -lspirv-cross-core -lspirv-cross-glsl -lspirv-cross-hlsl -lspirv-cross-msl -lspirv-cross-cpp -lspirv-cross-reflect -lspirv-cross-util",
            "include/spirv_cross",
        ),
    );

    await writeFile(
        path.join(libplaceboPkgConfigDir, "shaderc.pc"),
        pkgConfigFile(
            "shaderc",
            "${pcfiledir}/../vcpkg-installed",
            "Shader compiler provided through vcpkg",
            "2026.2.1",
            "-lshaderc -lglslang -lSPIRV-Tools-opt -lSPIRV-Tools -lshaderc_util",
            "include",
        ),
    );

    const configuredClangCl = findFirstExisting([
        process.env.CLANG_CL,
        path.join(process.env.ProgramFiles ?? "C:\\Program Files", "LLVM", "bin", "clang-cl.exe"),
        "D:\\Program Files\\LLVM\\bin\\clang-cl.exe",
    ]);
    const clangCl = configuredClangCl
        ? path.basename(configuredClangCl)
        : await findExecutable("clang-cl.exe", ["--version"]);

    if (!clangCl) {
        throw new Error("clang-cl was not found; install LLVM and add it to PATH");
    }

    const ninja = await findNinja();
    if (!ninja) {
        throw new Error("Ninja was not found; add it to PATH");
    }

    const meson = await findMeson();
    const environment = toolEnvironment(
        [
            ...ninja.paths,
            path.dirname(pkgConfig),
            configuredClangCl ? path.dirname(configuredClangCl) : undefined,
        ],
        {
            CC: clangCl,
            CXX: clangCl,
            PKG_CONFIG: path.basename(pkgConfig),
            PKG_CONFIG_PATH: libplaceboPkgConfigDir,
        },
    );

    const buildConfig = JSON.stringify({
        compiler: clangCl,
        ninja: ninja.command,
        pkgConfig: path.basename(pkgConfig),
        pkgConfigPath: libplaceboPkgConfigDir,
    });

    const buildConfigPath = path.join(libplaceboBuildDir, ".nictus-build.json");
    if (
        existsSyncNative(libplaceboBuildDir) &&
        (!existsSyncNative(buildConfigPath) ||
            (await readFile(buildConfigPath, "utf8")) !== buildConfig)
    ) {
        await removeDirectory(libplaceboBuildDir, convertThirdPartyDir);
    }

    const mesonArgs = [
        "setup",
        ...(existsSyncNative(path.join(libplaceboBuildDir, "build.ninja"))
            ? ["--reconfigure"]
            : []),
        libplaceboBuildDir,
        libplaceboSourceDir,
        "--backend=ninja",
        "--buildtype=release",
        "--default-library=shared",
        "-Db_vscrt=md",
        "-Dvulkan=disabled",
        "-Dopengl=disabled",
        "-Dd3d11=enabled",
        "-Dglslang=disabled",
        "-Dshaderc=enabled",
        "-Dlcms=disabled",
        "-Ddovi=disabled",
        "-Dlibdovi=disabled",
        "-Ddemos=false",
        "-Dtests=false",
    ];

    run(meson[0], [...meson.slice(1), ...mesonArgs], { env: environment });
    await writeFile(buildConfigPath, buildConfig);

    run(meson[0], [...meson.slice(1), "compile", "-C", libplaceboBuildDir], {
        env: environment,
    });
    await stageLibplacebo(vcpkgInstalled);

    console.log(`libplacebo: ${libplaceboInstallDir}`);
}

async function stageLibplacebo(vcpkgInstalled) {
    await removeDirectory(libplaceboInstallDir, convertThirdPartyDir);
    await mkdir(path.join(libplaceboInstallDir, "include"), { recursive: true });
    await mkdir(path.join(libplaceboInstallDir, "lib"), { recursive: true });
    await mkdir(path.join(libplaceboInstallDir, "bin"), { recursive: true });

    await cp(
        path.join(libplaceboSourceDir, "src", "include", "libplacebo"),
        path.join(libplaceboInstallDir, "include", "libplacebo"),
        { recursive: true },
    );

    await copyFile(
        path.join(libplaceboBuildDir, "src", "include", "libplacebo", "config.h"),
        path.join(libplaceboInstallDir, "include", "libplacebo", "config.h"),
    );

    await copyFile(
        path.join(libplaceboSourceDir, "LICENSE"),
        path.join(libplaceboInstallDir, "LICENSE"),
    );

    const files = await listFiles(path.join(libplaceboBuildDir, "src"));
    for (const file of files) {
        const name = path.basename(file).toLowerCase();
        if (name.endsWith(".dll")) {
            await copyFile(file, path.join(libplaceboInstallDir, "bin", path.basename(file)));
        } else if (name === "libplacebo.lib") {
            await copyFile(file, path.join(libplaceboInstallDir, "lib", path.basename(file)));
        }
    }

    const vcpkgBin = path.join(vcpkgInstalled, "bin");
    for (const file of await listTopLevelFiles(vcpkgBin)) {
        if (/^(shaderc|spirv-cross).*\.dll$/i.test(path.basename(file))) {
            await copyFile(file, path.join(libplaceboInstallDir, "bin", path.basename(file)));
        }
    }

    if (!(await libplaceboUsable())) {
        throw new Error("libplacebo installation is incomplete");
    }
}

async function ensureVcpkg() {
    if (process.env.VCPKG_ROOT) {
        return process.env.VCPKG_ROOT;
    }

    const globalVcpkg = findExecutablePath("vcpkg.exe");
    if (globalVcpkg) {
        return path.dirname(globalVcpkg);
    }

    const existing = [
        "C:\\Program Files\\vcpkg",
        "C:\\vcpkg",
        path.join(convertThirdPartyDir, "vcpkg"),
    ].find((candidate) => existsSyncNative(path.join(candidate, "vcpkg.exe")));
    if (existing) {
        return existing;
    }

    const destination = path.join(convertThirdPartyDir, "vcpkg");
    await mkdir(convertThirdPartyDir, { recursive: true });

    run("git", ["clone", "https://github.com/microsoft/vcpkg.git", destination]);
    runCmd("bootstrap-vcpkg.bat", ["-disableMetrics"], {
        cwd: destination,
        env: toolEnvironment([destination]),
    });

    if (!existsSyncNative(path.join(destination, "vcpkg.exe"))) {
        throw new Error("vcpkg bootstrap did not produce vcpkg.exe");
    }

    return destination;
}

async function assertNativeDependencies() {
    if (!existsSyncNative(path.join(webRtcSourceDir, "out", webRtcProfile, "obj", "webrtc.lib"))) {
        throw new Error("WebRTC is not prepared; run `node build.js setup`");
    }

    if (!(await ffmpegUsable(ffmpegDir))) {
        throw new Error("FFmpeg is not prepared; run `node build.js setup`");
    }

    if (!(await libplaceboUsable())) {
        throw new Error("libplacebo is not prepared; run `node build.js setup`");
    }
}

async function stageDistribution(hasNode) {
    await removeDirectory(distRoot, root);

    const nodeOutput = path.join(distRoot, "node");
    const routerOutput = path.join(distRoot, "router");
    const rendererOutput = path.join(distRoot, "renderer");
    const libraryOutput = path.join(distRoot, "lib");
    const outputs = [routerOutput, rendererOutput, libraryOutput];
    if (hasNode) {
        outputs.push(nodeOutput);
    }

    await Promise.all(outputs.map((directory) => mkdir(directory, { recursive: true })));

    const cargoOutput = path.join(root, "target", cargoProfile);
    if (hasNode) {
        await copyFile(
            path.join(cargoOutput, executableName("node")),
            path.join(nodeOutput, executableName("node")),
        );

        await copyFile(path.join(appsDir, "node", "node.toml"), path.join(nodeOutput, "node.toml"));
    }

    await copyFile(
        path.join(cargoOutput, executableName("router")),
        path.join(routerOutput, executableName("router")),
    );

    const runtimeSources = [
        path.join(ffmpegDir, "bin"),
        path.join(libplaceboInstallDir, "bin"),
        process.platform === "win32"
            ? path.join(process.env.SystemRoot ?? "C:\\Windows", "System32")
            : undefined,
    ].filter(Boolean);

    const runtimeFiles = await collectRuntimeFiles(runtimeSources);
    for (const [name, source] of runtimeFiles) {
        await copyFile(source, path.join(libraryOutput, name));
        if (hasNode) {
            await copyFile(source, path.join(nodeOutput, name));
        }
    }

    await cp(path.join(rendererDir, "dist"), rendererOutput, { recursive: true });
    await cp(path.join(rendererDir, "dist"), path.join(routerOutput, "browser"), {
        recursive: true,
    });

    await copyFile(path.join(root, "LICENSE"), path.join(distRoot, "LICENSE"));

    const manifest = {
        builtAt: new Date().toISOString(),
        profile,
        platform: process.platform,
        architecture: process.arch,
        node: hasNode ? relativePath(nodeOutput) : undefined,
        router: relativePath(routerOutput),
        renderer: relativePath(rendererOutput),
        libraries: relativePath(libraryOutput),
        runtimes: Array.from(runtimeFiles.keys()).sort(),
    };

    await writeFile(path.join(distRoot, "manifest.json"), `${JSON.stringify(manifest, null, 4)}\n`);
}

async function collectRuntimeFiles(directories) {
    const wanted =
        /^(rtc|av(?:codec|device|filter|format|util)|sw(?:resample|scale)|libplacebo|shaderc|spirv-cross).*\.dll$/i;
    const systemRuntime = /^(vcruntime140|vcruntime140_1|msvcp140|msvcp140_atomic_wait)\.dll$/i;
    const result = new Map();
    const systemDirectory = path.join(process.env.SystemRoot ?? "C:\\Windows", "System32");

    for (const directory of directories) {
        const files =
            path.resolve(directory) === path.resolve(systemDirectory)
                ? await listTopLevelFiles(directory)
                : await listFiles(directory);
        for (const file of files) {
            const name = path.basename(file);
            if (wanted.test(name) || systemRuntime.test(name)) {
                result.set(name.toLowerCase(), file);
            }
        }
    }

    return new Map(Array.from(result, ([name, file]) => [path.basename(file), file]));
}

async function cleanOutputs() {
    await removeDirectory(distRoot, root);
    await removeDirectory(streamingBuildDir, streamingCxxDir);
}

async function ffmpegUsable(directory) {
    if (!directory) {
        return false;
    }

    const d3d11Header = path.join(directory, "include", "libavutil", "hwcontext_d3d11va.h");
    if (!existsSyncNative(d3d11Header)) {
        return false;
    }

    const header = await readFile(d3d11Header, "utf8");
    const deviceContextStart = header.indexOf("typedef struct AVD3D11VADeviceContext");
    const deviceContextEnd = header.indexOf("} AVD3D11VADeviceContext;", deviceContextStart);
    if (
        deviceContextStart < 0 ||
        deviceContextEnd < 0 ||
        !header.slice(deviceContextStart, deviceContextEnd).includes("BindFlags")
    ) {
        return false;
    }

    return (
        existsSyncNative(path.join(directory, "include", "libavcodec", "avcodec.h")) &&
        existsSyncNative(path.join(directory, "lib", importLibraryName("avcodec"))) &&
        existsSyncNative(path.join(directory, "lib", importLibraryName("avutil"))) &&
        (await listTopLevelFiles(path.join(directory, "bin"))).some((file) =>
            file.toLowerCase().endsWith(".dll"),
        )
    );
}

async function libplaceboUsable() {
    return (
        existsSyncNative(
            path.join(libplaceboInstallDir, "include", "libplacebo", "colorspace.h"),
        ) &&
        existsSyncNative(path.join(libplaceboInstallDir, "lib", importLibraryName("libplacebo"))) &&
        (await listTopLevelFiles(path.join(libplaceboInstallDir, "bin"))).some((file) =>
            /libplacebo.*\.dll$/i.test(file),
        )
    );
}

async function downloadFile(url, destination) {
    const curl = await findExecutable("curl.exe", ["--version"]);
    if (curl) {
        run(curl, [
            "--location",
            "--fail",
            "--retry",
            "5",
            "--retry-delay",
            "2",
            "--continue-at",
            "-",
            "--output",
            destination,
            url,
        ]);

        return;
    }

    const response = await fetch(url);
    if (!response.ok) {
        throw new Error(`download failed with HTTP ${response.status}: ${url}`);
    }

    await writeFile(destination, Buffer.from(await response.arrayBuffer()));
}

async function extractArchive(archive, destination) {
    if (process.platform === "win32") {
        runPowerShellScript(
            `Expand-Archive -LiteralPath '${archive.replaceAll("'", "''")}' ` +
                `-DestinationPath '${destination.replaceAll("'", "''")}' -Force`,
        );

        return;
    }

    run("tar", ["-xf", archive, "-C", destination]);
}

function pkgConfigFile(name, prefix, description, version, libraries, includeDirectory) {
    return [
        `prefix=${prefix.replaceAll("\\", "/")}`,
        "exec_prefix=${prefix}",
        "libdir=${prefix}/lib",
        `includedir=${prefix}/${includeDirectory}`,
        "",
        `Name: ${name}`,
        `Description: ${description}`,
        `Version: ${version}`,
        `Libs: -L\${libdir} ${libraries}`,
        "Cflags: -I${includedir}",
        "",
    ].join("\n");
}

function depotToolsEnvironment() {
    return toolEnvironment([depotToolsDir, depotToolsBootstrapDir], {
        DEPOT_TOOLS_UPDATE: "0",
        DEPOT_TOOLS_WIN_TOOLCHAIN: "0",
        PYTHONIOENCODING: "utf-8",
        PYTHONUTF8: "1",
        VSLANG: "1033",
    });
}

function toolEnvironment(directories, overrides = {}) {
    const environment = {
        ...process.env,
        ...overrides,
    };
    const searchPaths = [...directories, ...(environment.PATH ?? "").split(path.delimiter)].filter(
        Boolean,
    );

    environment.PATH = Array.from(new Set(searchPaths)).join(path.delimiter);
    return environment;
}

async function setGeneratedEnvironmentVariable(directory, name, value) {
    for (const architecture of ["x86", "x64"]) {
        const environmentFile = path.join(directory, `environment.${architecture}`);
        if (!existsSyncNative(environmentFile)) {
            continue;
        }

        const prefix = `${name.toLowerCase()}=`;
        const entries = (await readFile(environmentFile, "utf8"))
            .split("\0")
            .filter(Boolean)
            .filter((entry) => !entry.toLowerCase().startsWith(prefix));
        entries.push(`${name}=${value}`);

        await writeFile(environmentFile, `${entries.join("\0")}\0\0`, "utf8");
    }
}

async function ensureWindowsSdkEnvironment(directory) {
    const windowsKits = path.join(
        process.env.ProgramFilesX86 ?? "C:\\Program Files (x86)",
        "Windows Kits",
        "10",
    );
    const libRoot = path.join(windowsKits, "Lib");
    const versions = (await readdir(libRoot, { withFileTypes: true }))
        .filter((entry) => entry.isDirectory())
        .map((entry) => entry.name)
        .sort((left, right) => right.localeCompare(left, undefined, { numeric: true }));
    const version = versions.find((candidate) =>
        existsSyncNative(path.join(libRoot, candidate, "um", "x64", "advapi32.lib")),
    );
    if (!version) {
        throw new Error("Windows SDK libraries were not found");
    }

    const includePaths = ["ucrt", "um", "shared", "winrt", "cppwinrt"].map((name) =>
        path.join(windowsKits, "Include", version, name),
    );
    for (const architecture of ["x86", "x64"]) {
        const environmentFile = path.join(directory, `environment.${architecture}`);
        if (!existsSyncNative(environmentFile)) {
            continue;
        }

        const entries = (await readFile(environmentFile, "utf8")).split("\0").filter(Boolean);
        appendGeneratedEnvironmentPaths(entries, "INCLUDE", includePaths, ";");
        appendGeneratedEnvironmentPaths(
            entries,
            "LIB",
            [
                path.join(libRoot, version, "ucrt", architecture),
                path.join(libRoot, version, "um", architecture),
            ],
            ";",
        );
        appendGeneratedEnvironmentPaths(
            entries,
            "PATH",
            [path.join(windowsKits, "bin", version, architecture)],
            path.delimiter,
        );

        await writeFile(environmentFile, `${entries.join("\0")}\0\0`, "utf8");
    }
}

function appendGeneratedEnvironmentPaths(entries, name, additions, separator) {
    const index = entries.findIndex((entry) =>
        entry.toLowerCase().startsWith(`${name.toLowerCase()}=`),
    );
    const current = index >= 0 ? entries[index].slice(name.length + 1) : "";
    const values = current.split(separator).filter(Boolean);
    for (const addition of additions) {
        if (!values.includes(addition)) {
            values.push(addition);
        }
    }

    const entry = `${name}=${values.join(separator)}`;
    if (index >= 0) {
        entries[index] = entry;
    } else {
        entries.push(entry);
    }
}

async function patchWebRtcSources() {
    const rtpConfig = path.join(webRtcSourceDir, "call", "rtp_config.cc");
    if (!existsSyncNative(rtpConfig)) {
        return;
    }

    const source = await readFile(rtpConfig, "utf8");
    const patched = source.replace(
        "stream_config.rtx.emplace();",
        "stream_config.rtx.emplace(RtpStreamConfig::Rtx{});",
    );
    if (patched !== source) {
        await writeFile(rtpConfig, patched);
    }
}

async function findMeson() {
    const meson = findExecutablePath("meson.exe") ?? findExecutablePath("meson");
    if (meson) {
        return [meson];
    }

    const python = findExecutablePath("python.exe") ?? findExecutablePath("python");
    if (python) {
        const result = spawnSync(python, ["-c", "import mesonbuild"], {
            stdio: "ignore",
        });

        if (result.status === 0) {
            return [python, "-m", "mesonbuild.mesonmain"];
        }
    }

    throw new Error("Meson was not found; install it with `python -m pip install meson`");
}

async function findNinja() {
    const executable = await findExecutable("ninja.exe");
    if (executable) {
        return {
            command: executable,
            paths: [],
        };
    }

    const programFiles = process.env.ProgramFiles ?? "C:\\Program Files";
    const script = [
        `$patterns = @(`,
        `    '${programFiles.replaceAll("'", "''")}\\Microsoft Visual Studio\\*\\*\\Common7\\IDE\\CommonExtensions\\Microsoft\\CMake\\Ninja\\ninja.exe',`,
        `    '${programFiles.replaceAll("'", "''")}\\Microsoft Visual Studio\\*\\Common7\\IDE\\CommonExtensions\\Microsoft\\CMake\\Ninja\\ninja.exe'`,
        `)`,
        `$match = Get-ChildItem -Path $patterns -ErrorAction SilentlyContinue | Select-Object -First 1`,
        `if ($match) { $match.FullName }`,
    ].join("\n");

    const result = spawnSync(
        powershellExecutable(),
        ["-NoProfile", "-NonInteractive", "-Command", script],
        { encoding: "utf8" },
    );

    const executablePath = result.status === 0 ? result.stdout.trim() : "";
    if (!executablePath) {
        return undefined;
    }

    return {
        command: path.basename(executablePath),
        paths: [path.dirname(executablePath)],
    };
}

async function findExecutable(name, versionArgs = ["--version"], fallbackArgs) {
    const candidates = [name, ...(fallbackArgs ? [fallbackArgs[0]] : [])];
    for (const candidate of candidates) {
        const result = spawnSync(candidate, versionArgs, { stdio: "ignore" });
        if (!result.error && result.status === 0) {
            return candidate;
        }
    }

    const where = spawnSync("where.exe", [name], { encoding: "utf8" });
    if (where.status === 0) {
        return name;
    }

    return undefined;
}

function findExecutablePath(name) {
    const where = spawnSync("where.exe", [name], { encoding: "utf8" });
    if (where.status !== 0) {
        return undefined;
    }

    return where.stdout.split(/\r?\n/).find(Boolean)?.trim();
}

function findFirstExisting(candidates) {
    return candidates.find((candidate) => candidate && existsSyncNative(candidate));
}

function cargoExecutable() {
    if (process.env.CARGO) {
        return process.env.CARGO;
    }

    if (process.env.CARGO_HOME) {
        const candidate = path.join(
            process.env.CARGO_HOME,
            "bin",
            process.platform === "win32" ? "cargo.exe" : "cargo",
        );

        if (existsSyncNative(candidate)) {
            return candidate;
        }
    }

    return "cargo";
}

function rustEnvironment() {
    const rustFlags = [process.env.RUSTFLAGS, "-C target-feature=+crt-static"]
        .filter(Boolean)
        .join(" ");
    return {
        ...process.env,
        RUSTFLAGS: rustFlags,
    };
}

function importLibraryName(name) {
    return process.platform === "win32" ? `${name}.lib` : `lib${name}.a`;
}

function executableName(name) {
    return process.platform === "win32" ? `${name}.exe` : name;
}

function relativePath(target) {
    return path.relative(root, target).replaceAll("\\", "/");
}

function runYarn(commandArgs) {
    runCmd("yarn", commandArgs);
}

function runCmd(file, commandArgs, options = {}) {
    console.log(`> ${file} ${commandArgs.join(" ")}`);
    runPowerShellScript(powershellCommand(file, commandArgs), {
        ...options,
        log: false,
    });
}

function run(file, commandArgs, options = {}) {
    if (options.log !== false) {
        console.log(`> ${file} ${commandArgs.join(" ")}`);
    }

    const result = spawnSync(file, commandArgs, {
        cwd: options.cwd ?? root,
        env: options.env ?? process.env,
        stdio: "inherit",
    });

    if (result.error) {
        throw result.error;
    }

    if (result.status !== 0) {
        throw new Error(`${file} exited with code ${result.status ?? "unknown"}`);
    }
}

function runPowerShellScript(script, options = {}) {
    run(powershellExecutable(), ["-NoProfile", "-NonInteractive", "-Command", script], options);
}

function powershellExecutable() {
    return path.join(
        process.env.SystemRoot ?? "C:\\Windows",
        "System32",
        "WindowsPowerShell",
        "v1.0",
        "powershell.exe",
    );
}

function powershellCommand(file, commandArgs) {
    const command = [file, ...commandArgs].map(powershellQuote).join(" ");

    return `& ${command}; exit $LASTEXITCODE`;
}

function powershellQuote(value) {
    return `'${value.replaceAll("'", "''")}'`;
}

async function listFiles(directory) {
    const files = [];
    let entries;
    try {
        entries = await readdir(directory, { withFileTypes: true });
    } catch {
        return files;
    }

    for (const entry of entries) {
        const candidate = path.join(directory, entry.name);
        if (entry.isDirectory()) {
            files.push(...(await listFiles(candidate)));
        } else if (entry.isFile()) {
            files.push(candidate);
        }
    }

    return files;
}

async function listTopLevelFiles(directory) {
    try {
        return (await readdir(directory, { withFileTypes: true }))
            .filter((entry) => entry.isFile())
            .map((entry) => path.join(directory, entry.name));
    } catch {
        return [];
    }
}

async function removeDirectory(target, parent) {
    if (!existsSyncNative(target)) {
        return;
    }

    const relative = path.relative(path.resolve(parent), path.resolve(target));
    if (!relative || relative.startsWith("..") || path.isAbsolute(relative)) {
        throw new Error(`refusing to remove path outside ${parent}: ${target}`);
    }

    await rm(target, { recursive: true, force: true });
}

async function phase(name, task) {
    console.log(`\n[${name}]`);

    await task();
}

function fail(message) {
    console.error(message);

    process.exit(2);
}
