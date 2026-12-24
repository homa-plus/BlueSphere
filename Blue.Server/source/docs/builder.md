# Builder app

Soulshale Builder is a small window app for Windows, Linux and macOS that builds any version
of Soulshale, a branch of this repository or one of its commits, into a server folder,
optionally with the matching Open Bukkit Layer. It lives in its own repository,
[hthoene/soulshale-builder](https://github.com/hthoene/soulshale-builder), with releases of its
own (the Windows executable code-signed): download `soulshale-builder-<os>-<arch>.zip` from its
[newest release](https://github.com/hthoene/soulshale-builder/releases/latest) or from
[soulshale.org/downloads](https://soulshale.org/downloads#builder). Its README explains how to
use it.

The builder relies on these parts of this repository; change them only together with it:

- the source archives of GitHub (`codeload`) and the Git HTTP interface for the branch list,
- the workspace layout it checks (a workspace `Cargo.toml`, `crates/soulshale` with the package
  `soulshale`),
- `rust-toolchain.toml`, the cargo profiles `release`, `release-fast` and `dev`, the feature
  `release-allocator` of `soulshale` and `SOULSHALE_COMMIT` for the version line,
- the layer pin `crates/soulshale-plugin-bridge/openbukkit.txt` and the release asset names of
  the Open Bukkit Layer it downloads,
- the `soulshale-abi` pin of the layer (`openbukkit-jvm/Cargo.toml`), compared with this
  repository's history for the *Matching* layer.
