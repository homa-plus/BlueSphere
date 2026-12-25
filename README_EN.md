# BlueSphere

**BlueSphere** is a source-based server build and deployment toolkit written primarily in Go.

The project provides a way to assemble, modify, package and deploy custom server builds without distributing precompiled server binaries.

Instead of downloading ready-made binaries, BlueSphere works with source code and build-time modifications, allowing the target environment to produce its own server build.

## Core concepts

### Source-based builds

BlueSphere is designed around building server distributions from source.

The build process is coordinated by a central build tool that handles:

- Source preparation and deployment.
- Dependency management.
- Applying modifications to the source tree.
- Build configuration.
- Compilation and packaging.

The build system aims to keep the process reproducible and minimize unnecessary rebuilds.

## Core components

BlueSphere consists of several independent components:

| Component | Responsibility |
|---|---|
| `bluesphere` | Main management process. (also named ras restartutl) Controls `buildtool`, monitors its execution and restarts it after crashes. |
| `buildtool` | Handles the build pipeline, configuration, source preparation, compilation, packaging and launching the target server project. |
| `inject` | Embeds the current configuration directly into the executable file, allowing the resulting binary to carry its own configuration. |
| `packdir` | Packages directory contents into the `.pq` distribution format. |

## Distribution format

BlueSphere uses the `.pq` format for storing packaged server data.

The format combines:

- Protocol Buffers for structured metadata.
- Zstandard (Zstd) compression.
- CRC32 checksums for individual files.

This provides compact storage, integrity verification and efficient distribution.

## Virtual filesystem

BlueSphere uses a virtual filesystem to integrate packed data directly into the build environment without requiring complete extraction.

The virtual filesystem serves several purposes:

- **Direct access to `.pq` archives:** expose packed files as regular filesystem entries, allowing build tools and compilers to work with packaged source trees.
- **Transparent compression:** provide on-demand decompression when files are accessed and compression when modified data is written back.
- **Reduced disk usage:** avoid maintaining multiple fully extracted copies of source trees and build inputs.
- **Selective materialization:** modified or generated files can be materialized on disk when direct filesystem access is required.

The goal is to make packed data behave like an ordinary filesystem from the perspective of build tools, while retaining the storage efficiency of the `.pq` format.

The implementation is designed with cross-platform support in mind, including WinFsp and FUSE-compatible filesystem backends.

## Design goals

- **Source-first:** build distributions from source rather than distribute precompiled binaries.
- **Modularity:** separate build orchestration, source injection and packaging.
- **Portability:** support different operating systems and architectures.
- **Efficiency:** minimize unnecessary extraction, copying and recompilation.
- **Integrity:** verify packaged data with per-file checksums.
- **Extensibility:** allow server implementations and their source modifications to evolve independently.

## Development status

BlueSphere is under active development.

Some subsystems are experimental, and implementation details may change as the build pipeline and filesystem integration evolve.