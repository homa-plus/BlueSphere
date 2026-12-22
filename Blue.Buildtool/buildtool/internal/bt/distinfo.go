package bt

import (
	"sort"

	"github.com/klauspost/compress/zstd"
	"google.golang.org/protobuf/encoding/protowire"
)

const distinfoFormat = 2

// Distinfo is a deterministic build fingerprint. It is assembled from package
// manifests and archive entry metadata; package files are not extracted.
type Distinfo struct {
	Format   int
	Core     string
	Target   string
	Build    Step
	Order    []string
	Packages []distPackage
}

type distFile struct {
	Name  string
	Size  uint64
	CRC32 uint32
}

type distPackage struct {
	ID           string
	Role         string
	Version      string
	Priority     int
	Dependencies []Dependency
	Tools        []Tool
	Files        []distFile
}

// Distinfo uses this protobuf wire schema (all fields are proto3):
//
//	Distinfo:   1 format, 2 core, 3 target, 4 build, 5 order[], 6 packages[]
//	Step:       1 command, 2 result
//	Package:    1 id, 2 role, 3 version, 4 priority, 5 dependencies[],
//	             6 tools[], 7 files[]
//	Dependency: 1 id, 2 version
//	Tool:       1 name, 2 path, 3 phase, 4 apply, 5 args[]
//	File:       1 name, 2 size, 3 crc32
//
// The wire encoding is implemented with protowire to avoid generated runtime
// message code in the buildtool binary. Repeated fields retain their semantic
// order; file entries are sorted by name before encoding.

// BuildDistinfo forms the build fingerprint in application order, serializes
// it as protobuf, and compresses it with Zstandard. The output is deterministic.
func BuildDistinfo(core, target string, build Step, order []*Package) ([]byte, error) {
	d := Distinfo{
		Format: distinfoFormat,
		Core:   core,
		Target: target,
		Build:  build,
	}
	for _, p := range order {
		files := make([]distFile, 0, len(p.Entries))
		for _, e := range p.Entries {
			files = append(files, distFile{Name: e.Name, Size: e.Size, CRC32: e.CRC})
		}
		sort.Slice(files, func(i, j int) bool { return files[i].Name < files[j].Name })
		d.Order = append(d.Order, p.ID)
		d.Packages = append(d.Packages, distPackage{
			ID:           p.ID,
			Role:         p.Role,
			Version:      p.Manifest.Version,
			Priority:     p.Manifest.Priority,
			Dependencies: p.Manifest.Dependencies,
			Tools:        p.Manifest.Tools,
			Files:        files,
		})
	}

	enc, err := zstd.NewWriter(nil,
		zstd.WithEncoderConcurrency(1),
		zstd.WithEncoderLevel(zstd.SpeedBetterCompression),
	)
	if err != nil {
		return nil, err
	}
	defer enc.Close()

	return enc.EncodeAll(marshalDistinfo(&d), nil), nil
}

const (
	fDistFormat   protowire.Number = 1
	fDistCore     protowire.Number = 2
	fDistTarget   protowire.Number = 3
	fDistBuild    protowire.Number = 4
	fDistOrder    protowire.Number = 5
	fDistPackages protowire.Number = 6

	fStepCommand protowire.Number = 1
	fStepResult  protowire.Number = 2

	fPackageID       protowire.Number = 1
	fPackageRole     protowire.Number = 2
	fPackageVersion  protowire.Number = 3
	fPackagePriority protowire.Number = 4
	fPackageDeps     protowire.Number = 5
	fPackageTools    protowire.Number = 6
	fPackageFiles    protowire.Number = 7

	fDependencyID      protowire.Number = 1
	fDependencyVersion protowire.Number = 2

	fToolName  protowire.Number = 1
	fToolPath  protowire.Number = 2
	fToolPhase protowire.Number = 3
	fToolApply protowire.Number = 4
	fToolArgs  protowire.Number = 5

	fFileName  protowire.Number = 1
	fFileSize  protowire.Number = 2
	fFileCRC32 protowire.Number = 3
)

func marshalDistinfo(d *Distinfo) []byte {
	var b []byte
	b = appendVarintField(b, fDistFormat, uint64(d.Format))
	b = appendStringField(b, fDistCore, d.Core)
	b = appendStringField(b, fDistTarget, d.Target)
	b = appendBytesField(b, fDistBuild, marshalStep(&d.Build))
	for _, id := range d.Order {
		b = appendStringField(b, fDistOrder, id)
	}
	for i := range d.Packages {
		b = appendBytesField(b, fDistPackages, marshalDistPackage(&d.Packages[i]))
	}
	return b
}

func marshalStep(s *Step) []byte {
	var b []byte
	b = appendStringField(b, fStepCommand, s.Command)
	b = appendStringField(b, fStepResult, s.Result)
	return b
}

func marshalDistPackage(p *distPackage) []byte {
	var b []byte
	b = appendStringField(b, fPackageID, p.ID)
	b = appendStringField(b, fPackageRole, p.Role)
	b = appendStringField(b, fPackageVersion, p.Version)
	b = appendVarintField(b, fPackagePriority, uint64(int64(p.Priority)))
	for i := range p.Dependencies {
		b = appendBytesField(b, fPackageDeps, marshalDependency(&p.Dependencies[i]))
	}
	for i := range p.Tools {
		b = appendBytesField(b, fPackageTools, marshalTool(&p.Tools[i]))
	}
	for i := range p.Files {
		b = appendBytesField(b, fPackageFiles, marshalDistFile(&p.Files[i]))
	}
	return b
}

func marshalDependency(d *Dependency) []byte {
	var b []byte
	b = appendStringField(b, fDependencyID, d.ID)
	b = appendStringField(b, fDependencyVersion, d.Version)
	return b
}

func marshalTool(t *Tool) []byte {
	var b []byte
	b = appendStringField(b, fToolName, t.Name)
	b = appendStringField(b, fToolPath, t.Path)
	b = appendStringField(b, fToolPhase, t.Phase)
	b = appendStringField(b, fToolApply, t.Apply)
	for _, arg := range t.Args {
		b = appendStringField(b, fToolArgs, arg)
	}
	return b
}

func marshalDistFile(f *distFile) []byte {
	var b []byte
	b = appendStringField(b, fFileName, f.Name)
	b = appendVarintField(b, fFileSize, f.Size)
	b = appendVarintField(b, fFileCRC32, uint64(f.CRC32))
	return b
}

func appendStringField(b []byte, number protowire.Number, value string) []byte {
	if value == "" {
		return b
	}
	b = protowire.AppendTag(b, number, protowire.BytesType)
	return protowire.AppendString(b, value)
}

func appendVarintField(b []byte, number protowire.Number, value uint64) []byte {
	if value == 0 {
		return b
	}
	b = protowire.AppendTag(b, number, protowire.VarintType)
	return protowire.AppendVarint(b, value)
}

func appendBytesField(b []byte, number protowire.Number, value []byte) []byte {
	b = protowire.AppendTag(b, number, protowire.BytesType)
	return protowire.AppendBytes(b, value)
}
