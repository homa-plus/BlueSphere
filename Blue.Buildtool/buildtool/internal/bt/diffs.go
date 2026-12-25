package bt

import (
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path"
	"path/filepath"
	"sort"
	"strings"
	"time"
)

// PatchFile describes one file change parsed from a diff.
type PatchFile struct {
	OldPath string
	NewPath string

	IsNew    bool
	IsDelete bool
	IsCopy   bool
	IsRename bool

	// Apply applies this file's part of the parsed diff to the old file content.
	Apply func(src []byte) ([]byte, error)
}

// DiffParser parses a patch and returns all file changes described by it.
type DiffParser func(patch []byte) ([]PatchFile, error)

// DiffSuffixes — расширения файлов патчей в каталоге diff.
var diffSuffixes = []string{".diff", ".patch"}

// ApplyDiffs parses each patch and applies its changes to the paths declared
// in the patch headers. Patch archive entry names are only identifiers; they
// no longer determine source paths.
//
// All file results from one patch are calculated before any of them are
// written. New files, deletions, copies, and renames are handled explicitly.
// The returned map contains creation times to expose for files that remain.
func ApplyDiffs(buildDir string, order []*Package, parse DiffParser, say Printer) (map[string]time.Time, error) {
	times := make(map[string]time.Time)
	for _, pkg := range order {
		entries := append([]Entry(nil), pkg.Entries...)
		sort.Slice(entries, func(i, j int) bool {
			return entries[i].Name < entries[j].Name
		})

		for _, entry := range entries {
			name, err := cleanEntryName(entry.Name)
			if err != nil {
				return nil, fmt.Errorf("%s: %w", pkg.ID, err)
			}
			if !strings.HasPrefix(name, "diff/") || !isDiffSuffix(filepath.Ext(name)) {
				continue
			}

			patch, err := entry.Read()
			if err != nil {
				return nil, fmt.Errorf("%s: reading diff %s: %w", pkg.ID, name, err)
			}
			if parse == nil {
				return nil, fmt.Errorf("%s: diff %s: no diff parser configured", pkg.ID, name)
			}
			changes, err := parse(patch)
			if err != nil {
				return nil, fmt.Errorf("%s: diff %s: %w", pkg.ID, name, err)
			}
			if len(changes) == 0 {
				return nil, fmt.Errorf("%s: diff %s: patch contains no file changes", pkg.ID, name)
			}

			type result struct {
				oldPath string
				newPath string
				content []byte
				deleted bool
				renamed bool
				created time.Time
			}
			results := make([]result, 0, len(changes))
			destinations := make(map[string]struct{}, len(changes))

			for i, change := range changes {
				if change.Apply == nil {
					return nil, fmt.Errorf("%s: diff %s: file change %d has no apply function", pkg.ID, name, i+1)
				}

				oldRel := ""
				if !change.IsNew {
					oldRel, err = cleanPatchPath(change.OldPath)
					if err != nil {
						return nil, fmt.Errorf("%s: diff %s: invalid old path %q: %w", pkg.ID, name, change.OldPath, err)
					}
				} else if change.OldPath != "" {
					return nil, fmt.Errorf("%s: diff %s: new file unexpectedly has an old path %q", pkg.ID, name, change.OldPath)
				}

				newRel := ""
				if !change.IsDelete {
					newRel, err = cleanPatchPath(change.NewPath)
					if err != nil {
						return nil, fmt.Errorf("%s: diff %s: invalid new path %q: %w", pkg.ID, name, change.NewPath, err)
					}
				} else if change.NewPath != "" {
					return nil, fmt.Errorf("%s: diff %s: deleted file unexpectedly has a new path %q", pkg.ID, name, change.NewPath)
				}

				var src []byte
				var sourceCreated time.Time
				sourceExists := false
				if oldRel != "" {
					sourcePath := packageSourcePath(buildDir, pkg.ID, oldRel)
					info, statErr := os.Stat(sourcePath)
					if statErr == nil {
						sourceExists = true
						sourceCreated = FileCreationTime(info)
					} else if !errors.Is(statErr, fs.ErrNotExist) {
						return nil, fmt.Errorf("%s: diff %s: stat source %s: %w", pkg.ID, name, oldRel, statErr)
					}

					src, err = os.ReadFile(sourcePath)
					if errors.Is(err, fs.ErrNotExist) {
						src = nil
					} else if err != nil {
						return nil, fmt.Errorf("%s: diff %s: reading source %s: %w", pkg.ID, name, oldRel, err)
					}
				}

				pathChanged := oldRel != "" && newRel != "" && oldRel != newRel
				if !change.IsNew && (change.IsRename || change.IsCopy || pathChanged) && !sourceExists {
					return nil, fmt.Errorf("%s: diff %s: source file %s for rename/copy does not exist", pkg.ID, name, oldRel)
				}

				if change.IsNew {
					targetPath := packageSourcePath(buildDir, pkg.ID, newRel)
					if _, statErr := os.Stat(targetPath); statErr == nil {
						return nil, fmt.Errorf("%s: diff %s: cannot create %s because it already exists", pkg.ID, name, newRel)
					} else if !errors.Is(statErr, fs.ErrNotExist) {
						return nil, fmt.Errorf("%s: diff %s: stat new target %s: %w", pkg.ID, name, newRel, statErr)
					}
				} else if pathChanged {
					targetPath := packageSourcePath(buildDir, pkg.ID, newRel)
					if _, statErr := os.Stat(targetPath); statErr == nil {
						return nil, fmt.Errorf("%s: diff %s: cannot move %s to %s because the target already exists", pkg.ID, name, oldRel, newRel)
					} else if !errors.Is(statErr, fs.ErrNotExist) {
						return nil, fmt.Errorf("%s: diff %s: stat target %s: %w", pkg.ID, name, newRel, statErr)
					}
				}

				content, err := change.Apply(src)
				if err != nil {
					target := oldRel
					if target == "" {
						target = newRel
					}
					return nil, fmt.Errorf("%s: diff %s: applying to %s: %w", pkg.ID, name, target, err)
				}

				created := pkg.Timestamp
				if sourceCreated.After(created) {
					created = sourceCreated
				}
				// A previous diff in this package may already have established a
				// later virtual creation time for the source path.
				if oldRel != "" {
					oldKey := filepath.ToSlash(filepath.Join(pkg.ID, "source", filepath.FromSlash(oldRel)))
					if previous := times[oldKey]; previous.After(created) {
						created = previous
					}
				}

				if !change.IsDelete {
					if _, exists := destinations[newRel]; exists {
						return nil, fmt.Errorf("%s: diff %s: more than one file change targets %s", pkg.ID, name, newRel)
					}
					destinations[newRel] = struct{}{}
				}

				results = append(results, result{
					oldPath: oldRel,
					newPath: newRel,
					content: content,
					deleted: change.IsDelete,
					renamed: !change.IsCopy && pathChanged,
					created: created,
				})
			}

			// Only write after every file in this patch has been applied successfully.
			for _, applied := range results {
				if applied.deleted {
					if err := os.Remove(packageSourcePath(buildDir, pkg.ID, applied.oldPath)); err != nil && !errors.Is(err, fs.ErrNotExist) {
						return nil, fmt.Errorf("%s: diff %s: removing %s: %w", pkg.ID, name, applied.oldPath, err)
					}
					delete(times, filepath.ToSlash(filepath.Join(pkg.ID, "source", filepath.FromSlash(applied.oldPath))))
					say(3, "applied diff %s: removed %s", pkg.ID, filepath.ToSlash(applied.oldPath))
					continue
				}

				target := packageSourcePath(buildDir, pkg.ID, applied.newPath)
				if err := os.MkdirAll(filepath.Dir(target), 0o755); err != nil {
					return nil, fmt.Errorf("%s: diff %s: creating directory for %s: %w", pkg.ID, name, applied.newPath, err)
				}
				if err := os.WriteFile(target, applied.content, 0o644); err != nil {
					return nil, fmt.Errorf("%s: diff %s: writing %s: %w", pkg.ID, name, applied.newPath, err)
				}
				if applied.renamed {
					if err := os.Remove(packageSourcePath(buildDir, pkg.ID, applied.oldPath)); err != nil && !errors.Is(err, fs.ErrNotExist) {
						return nil, fmt.Errorf("%s: diff %s: removing renamed source %s: %w", pkg.ID, name, applied.oldPath, err)
					}
					delete(times, filepath.ToSlash(filepath.Join(pkg.ID, "source", filepath.FromSlash(applied.oldPath))))
				}

				key := filepath.ToSlash(filepath.Join(pkg.ID, "source", filepath.FromSlash(applied.newPath)))
				if !applied.created.IsZero() {
					if previous := times[key]; previous.After(applied.created) {
						applied.created = previous
					}
					times[key] = applied.created
				}
				say(3, "applied diff %s: %s", pkg.ID, filepath.ToSlash(applied.newPath))
			}
		}
	}
	return times, nil
}

func packageSourcePath(buildDir, packageID, rel string) string {
	return filepath.Join(buildDir, packageID, "source", filepath.FromSlash(rel))
}

func cleanPatchPath(name string) (string, error) {
	name = strings.ReplaceAll(name, "\\", "/")
	if name == "" || name == "/dev/null" {
		return "", errors.New("empty path")
	}
	if strings.ContainsRune(name, 0) || path.IsAbs(name) ||
		(len(name) >= 2 && ((name[0] >= 'a' && name[0] <= 'z') || (name[0] >= 'A' && name[0] <= 'Z')) && name[1] == ':') {
		return "", errors.New("absolute or invalid path")
	}
	clean := path.Clean(name)
	if clean == "." || clean == ".." || strings.HasPrefix(clean, "../") {
		return "", errors.New("path escapes the package source directory")
	}
	return clean, nil
}

func isDiffSuffix(ext string) bool {
	for _, suffix := range diffSuffixes {
		if ext == suffix {
			return true
		}
	}
	return false
}
