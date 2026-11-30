use super::Python;
use crate::{
    error::{Result, ResultExt, ensure},
    platform::Platform,
};
use std::{fs, path::Path};

pub(crate) struct Runtime;

impl Runtime {
    const DELVEWHEEL: &'static str = "delvewheel==1.13.3";
    const BUNDLE: &'static str = r#"
import hashlib
import os
import shutil
import sys
import warnings
from pathlib import Path
from delvewheel import _dll_list, _dll_utils

os.environ['PATH'] = sys.argv[1]
bridge = Path(sys.argv[2])
destination = Path(sys.argv[3])
architecture = sys.argv[4]
warnings.filterwarnings('error', message='.*newer platform toolset.*')
dependencies, _, _, _ = _dll_utils.get_all_needed(str(bridge), set(), None, 'raise', False, False)
inputs = {'p4rust-bridge.dll': bridge}
for dependency in map(Path, dependencies):
    name = dependency.name.lower()
    if not _dll_list.vc_redist.fullmatch(name):
        raise RuntimeError(f'Unexpected native dependency: {dependency}')
    inputs[name] = dependency
if not {'msvcp140.dll', 'vcruntime140.dll'} <= inputs.keys():
    raise RuntimeError('Missing private VC runtime dependencies')

digest = hashlib.sha256()
for name, path in sorted(inputs.items()):
    digest.update(name.encode('ascii') + hashlib.sha256(path.read_bytes()).digest())
bundle_id = digest.hexdigest()
assembly = f'P4Rust.VC.{bundle_id[:32]}'
manifest = f'{assembly}.manifest'
start = '<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">'
identity = f'<assemblyIdentity type="win32" name="{assembly}" version="1.0.0.0" processorArchitecture="{architecture}"/>'
application = f'<assemblyIdentity type="win32" name="P4Rust.Bridge" version="1.0.0.0" processorArchitecture="{architecture}"/>'
files = ''.join(f'<file name="{name}"/>' for name in sorted(inputs) if name != 'p4rust-bridge.dll')
(destination / manifest).write_text(start + identity + files + '</assembly>', encoding='ascii')
(destination / 'bridge.manifest').write_text(
    start + application + '<dependency><dependentAssembly>' + identity +
    '</dependentAssembly></dependency></assembly>', encoding='ascii'
)
for name, path in sorted(inputs.items()):
    shutil.copyfile(path, destination / name)
    print(f'Bundled {name} ({path.stat().st_size} bytes)')
lines = [
    '/// Hash of the embedded native bundle inputs.',
    f'pub const BUNDLE_ID: &str = "{bundle_id}";',
    '/// Embedded bridge and private runtime assembly.',
    'pub const BUNDLE_FILES: &[(&str, &[u8])] = &[',
]
for name in sorted([*inputs, manifest, 'bridge.manifest']):
    lines.append(f'    ("{name}", include_bytes!("{name}")),')
(destination / 'bundle.rs').write_text('\n'.join([*lines, '];', '']), encoding='ascii')
"#;

    // Replace the temporary Windows archives with the linked bridge and its private runtime.
    pub(crate) fn native_bundle(root: &Path, platform: &Platform) -> Result<()> {
        Python::tools(root).context("Failed to prepare native bundle tooling")?;
        Python::run(root, &["python", "install", "--no-bin", "3.14"], false)
            .context("Failed to prepare native bundle interpreter")?;
        let interpreter = Python::interpreter(root, false)?;
        let interpreter = interpreter
            .to_str()
            .context("Failed to encode native bundle interpreter")?;
        let redist = root.join("vendor/msvc").join(&platform.target);
        ensure!(
            redist.is_dir(),
            "Failed to locate pinned VC runtime: {}",
            redist.display()
        );
        let redist = redist
            .to_str()
            .context("Failed to encode native redist path")?;
        let production = root.join("temp/native-production").join(&platform.target);
        let bridge = production.join("release-libraries/dependency-probe.dll");
        let bridge = bridge
            .to_str()
            .context("Failed to encode native bridge path")?;
        let staging = production.join("runtime-bundle");
        if staging
            .try_exists()
            .context("Failed to inspect native bundle staging")?
        {
            fs::remove_dir_all(&staging).context("Failed to clear native bundle staging")?;
        }
        fs::create_dir_all(&staging).context("Failed to create native bundle staging")?;
        Self::run(
            root,
            interpreter,
            Self::BUNDLE,
            &[
                redist,
                bridge,
                staging
                    .to_str()
                    .context("Failed to encode bundle staging")?,
                if platform.target.starts_with("aarch64") {
                    "arm64"
                } else {
                    "amd64"
                },
            ],
        )?;
        let destination = root.join("resources").join(&platform.target).join("native");
        fs::remove_dir_all(&destination).context("Failed to remove temporary native archives")?;
        fs::rename(&staging, &destination).context("Failed to stage packaged native bundle")
    }

    const CHECK_WHEEL: &'static str = r"
import os
import sys
import tempfile
from pathlib import Path
from zipfile import ZipFile
from delvewheel import _dll_utils

with ZipFile(sys.argv[1]) as wheel, tempfile.TemporaryDirectory() as directory:
    extensions = [name for name in wheel.namelist() if name.endswith('.pyd')]
    if len(extensions) != 1:
        raise RuntimeError(f'Unexpected extension set: {extensions}')
    extension = Path(directory) / Path(extensions[0]).name
    extension.write_bytes(wheel.read(extensions[0]))
    os.environ['PATH'] = ''
    _dll_utils.get_all_needed(str(extension), set(), None, 'raise', False, False)
    print(extension.name, 'imports:', sorted(_dll_utils.get_direct_needed(str(extension))))
";

    // Verify that the extension can start using only CPython and Windows system DLLs.
    pub(super) fn check_wheel(root: &Path, interpreter: &str, feature: &str) -> Result<()> {
        let mut wheel = None;
        for entry in
            fs::read_dir(root.join("temp/ci-artifacts")).context("Failed to list Windows wheels")?
        {
            let path = entry.context("Failed to read Windows wheel entry")?.path();
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            let platform = name.ends_with("-win_amd64.whl") || name.ends_with("-win_arm64.whl");
            let abi = super::wheels::Wheels::matches_abi(name, feature == "abi3t");
            if platform && abi {
                ensure!(
                    wheel.replace(path).is_none(),
                    "Failed to isolate one Windows wheel"
                );
            }
        }
        let wheel = wheel.context("Failed to find Windows wheel for dependency scan")?;
        let wheel = wheel
            .to_str()
            .context("Failed to encode Windows wheel path")?;
        Self::run(root, interpreter, Self::CHECK_WHEEL, &[wheel])
    }

    // Run the pinned PE dependency tooling with the release interpreter.
    pub(crate) fn run(root: &Path, interpreter: &str, code: &str, args: &[&str]) -> Result<()> {
        let mut command = vec![
            "run",
            "--no-project",
            "--python",
            interpreter,
            "--with",
            Self::DELVEWHEEL,
            "python",
            "-c",
            code,
        ];
        command.extend_from_slice(args);
        Python::run(root, &command, false)
            .context("Failed to run Windows PE dependency tooling")?;
        Ok(())
    }
}
