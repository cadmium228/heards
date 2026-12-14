// The Windows bundler packs every DLL next to the binary into the MSI.
// heards_lib.dll is a cdylib artifact for mobile targets, not used on desktop,
// and adds ~23 MB to the package.
import { rmSync } from "node:fs";

rmSync(new URL("../src-tauri/target/release/heards_lib.dll", import.meta.url), { force: true });
