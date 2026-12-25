package main

import (
	"bytes"
	"encoding/json"
	"flag"
	"fmt"
	"os"
	"path/filepath"
	"strings"

	"buildtool/packq"
	"gitignore"
)

func main() {
	source := flag.String("src", "", "Directory to archive")
	output := flag.String("out", "", "Output .pq file")
	name := flag.String("name", "", "Archive name (defaults to source directory name)")
	owner := flag.String("owner", "", "Archive owner")
	priority := flag.Uint("priority", 0, "Archive priority")
	noJSONMinify := flag.Bool("no-json-minify", false, "Do not minify JSON files")
	flag.Parse()

	if *source == "" || *output == "" {
		flag.Usage()
		os.Exit(2)
	}

	if err := build(*source, *output, packq.MetaData{
		Name:     *name,
		Owner:    *owner,
		Priority: *priority,
	}, !*noJSONMinify); err != nil {
		fmt.Fprintln(os.Stderr, "Pack failed:", err)
		os.Exit(1)
	}
}

func build(source, output string, meta packq.MetaData, minifyJSON bool) error {
	root, err := filepath.Abs(source)
	if err != nil {
		return fmt.Errorf("resolve source directory: %w", err)
	}

	info, err := os.Stat(root)
	if err != nil {
		return fmt.Errorf("source directory: %w", err)
	}
	if !info.IsDir() {
		return fmt.Errorf("source is not a directory: %s", root)
	}

	out, err := filepath.Abs(output)
	if err != nil {
		return fmt.Errorf("resolve output path: %w", err)
	}
	if strings.ToLower(filepath.Ext(out)) != ".pq" {
		return fmt.Errorf("output file must have .pq extension")
	}

	// Do not let the output archive become an input file on the next run.
	relOut, err := filepath.Rel(root, out)
	if err != nil {
		return fmt.Errorf("check output path: %w", err)
	}
	if relOut != ".." && !strings.HasPrefix(relOut, ".."+string(filepath.Separator)) && !filepath.IsAbs(relOut) {
		return fmt.Errorf("output archive must be outside the source directory")
	}

	if meta.Name == "" {
		meta.Name = filepath.Base(filepath.Clean(root))
	}

	// Each directory may carry its own .gitignore. Its rules apply to paths
	// below that directory, relative to it, as in git. Deeper files override
	// shallower ones. scopes is keyed by directory path relative to root
	// ("" is root), and a directory's file is loaded before its children are
	// visited because WalkDir visits a directory before its contents.
	scopes := make(map[string]*gitignore.GitIgnore)
	if err := loadScope(root, "", scopes); err != nil {
		return err
	}

	files := make([]packq.WFileEntry, 0)
	err = filepath.WalkDir(root, func(path string, entry os.DirEntry, walkErr error) error {
		if walkErr != nil {
			return walkErr
		}
		if path == root {
			return nil
		}

		rel, err := filepath.Rel(root, path)
		if err != nil {
			return fmt.Errorf("relative path for %s: %w", path, err)
		}
		relSlash := filepath.ToSlash(rel)

		// Ignore files are configuration, never archive content.
		if entry.Name() == ".gitignore" || entry.Name() == ".pqignore" {
			if entry.IsDir() {
				return filepath.SkipDir
			}
			return nil
		}

		if ignored(relSlash, entry.IsDir(), scopes) {
			if entry.IsDir() {
				return filepath.SkipDir
			}
			return nil
		}

		if entry.Type()&os.ModeSymlink != 0 {
			return fmt.Errorf("symbolic links are not supported: %s", path)
		}

		if entry.IsDir() {
			return loadScope(path, relSlash, scopes)
		}

		fileInfo, err := entry.Info()
		if err != nil {
			return err
		}
		if !fileInfo.Mode().IsRegular() {
			return fmt.Errorf("not a regular file: %s", path)
		}

		data, err := os.ReadFile(path)
		if err != nil {
			return fmt.Errorf("read %s: %w", path, err)
		}

		if minifyJSON && strings.EqualFold(filepath.Ext(entry.Name()), ".json") {
			var compact bytes.Buffer
			if err := json.Compact(&compact, data); err == nil {
				data = compact.Bytes()
			}
		}

		files = append(files, packq.WFileEntry{
			Name: relSlash,
			Data: &data,
		})
		return nil
	})
	if err != nil {
		return fmt.Errorf("scan source directory: %w", err)
	}

	if err := packq.WritePQ(out, meta, files); err != nil {
		return fmt.Errorf("write archive: %w", err)
	}

	fmt.Println("Pack completed!")
	fmt.Println("Source: ", root)
	fmt.Println("Files:  ", len(files))
	fmt.Println("Output: ", out)
	return nil
}

// loadScope combines .gitignore and .pqignore from dirPath, removes
// duplicate rules, and stores the resulting filter under relDir.
// .gitignore rules come first; .pqignore rules follow and can override them.
func loadScope(dirPath, relDir string, scopes map[string]*gitignore.GitIgnore) error {
	var combined strings.Builder
	seen := make(map[string]struct{})
	found := false

	for _, name := range []string{".gitignore", ".pqignore"} {
		data, err := os.ReadFile(filepath.Join(dirPath, name))
		if os.IsNotExist(err) {
			continue
		}
		if err != nil {
			return fmt.Errorf("read %s in %s: %w", name, dirPath, err)
		}
		found = true

		for _, line := range strings.Split(strings.ReplaceAll(string(data), "\r\n", "\n"), "\n") {
			rule := strings.TrimSpace(line)
			if rule == "" || strings.HasPrefix(rule, "#") {
				continue
			}
			if _, exists := seen[rule]; exists {
				continue
			}
			seen[rule] = struct{}{}
			combined.WriteString(rule)
			combined.WriteByte('\n')
		}
	}

	if !found {
		return nil
	}

	filter, err := gitignore.New([]byte(combined.String()))
	if err != nil {
		return fmt.Errorf("parse ignore rules in %s: %w", dirPath, err)
	}
	scopes[relDir] = filter
	return nil
}

// ignored reports whether relSlash is excluded. It checks the combined ignore
// rules of every ancestor directory, deepest first, against the path relative to
// that directory. The first file with a matching rule decides.
func ignored(relSlash string, isDir bool, scopes map[string]*gitignore.GitIgnore) bool {
	parts := strings.Split(relSlash, "/")
	for depth := len(parts) - 1; depth >= 0; depth-- {
		filter, ok := scopes[strings.Join(parts[:depth], "/")]
		if !ok {
			continue
		}
		sub := strings.Join(parts[depth:], "/")
		if matched, ign := filter.Decide(sub, isDir); matched {
			return ign
		}
	}
	return false
}
