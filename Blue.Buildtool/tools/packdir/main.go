package main

import (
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
	flag.Parse()

	if *source == "" || *output == "" {
		flag.Usage()
		os.Exit(2)
	}

	if err := build(*source, *output, packq.MetaData{
		Name:     *name,
		Owner:    *owner,
		Priority: *priority,
	}); err != nil {
		fmt.Fprintln(os.Stderr, "Pack failed:", err)
		os.Exit(1)
	}
}

func build(source, output string, meta packq.MetaData) error {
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

	// Only the root .gitignore is loaded. Its rules are evaluated against
	// paths relative to root, so they apply consistently at every depth.
	var filter *gitignore.GitIgnore
	ignorePath := filepath.Join(root, ".gitignore")
	ignoreData, err := os.ReadFile(ignorePath)
	if err != nil && !os.IsNotExist(err) {
		return fmt.Errorf("read .gitignore: %w", err)
	}
	if err == nil {
		filter, err = gitignore.New(ignoreData)
		if err != nil {
			return fmt.Errorf("parse .gitignore: %w", err)
		}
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

		// .gitignore files are configuration, never archive content.
		if entry.Name() == ".gitignore" {
			if entry.IsDir() {
				return filepath.SkipDir
			}
			return nil
		}

		if entry.Type()&os.ModeSymlink != 0 {
			return fmt.Errorf("symbolic links are not supported: %s", path)
		}

		if filter != nil && filter.Match(relSlash, entry.IsDir()) {
			if entry.IsDir() {
				return filepath.SkipDir
			}
			return nil
		}

		if entry.IsDir() {
			return nil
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
