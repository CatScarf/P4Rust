# Microsoft Visual C++ Redistributable

The Windows resource producer uses these Microsoft-signed runtime DLLs for the corresponding MSVC target. Each target directory contains the DLLs identified by the bridge's dependency scan.

| Target | File version | Source |
| --- | --- | --- |
| `x86_64-pc-windows-msvc` | 14.44.35211.0 | Visual Studio 2022 VC Redistributable |
| `aarch64-pc-windows-msvc` | 14.52.37029.0 | Visual Studio 2026 VC Redistributable |

These files are Microsoft redistributables distributed under the applicable Visual Studio license terms. Keep their filenames, contents, and signatures intact. Update the target's resource crate version when replacing its runtime files.

[Visual Studio 2022 redistribution](https://learn.microsoft.com/en-us/visualstudio/releases/2022/redistribution) · [Visual Studio 2026 redistribution](https://learn.microsoft.com/en-us/visualstudio/releases/2026/redistribution)
