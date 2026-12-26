package main

import (
	"os"
	"path/filepath"
	"testing"

	"buildtool/packq"
)

func TestBuildMinifiesJSONByDefault(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "source")
	if err := os.MkdirAll(source, 0o755); err != nil {
		t.Fatal(err)
	}
	input := "{\n  \"name\": \"BlueSphere\",\n  \"nested\": { \"enabled\": true }\n}\n"
	if err := os.WriteFile(filepath.Join(source, "config.json"), []byte(input), 0o644); err != nil {
		t.Fatal(err)
	}

	output := filepath.Join(root, "default.pq")
	if err := build(source, output, packq.MetaData{}, true); err != nil {
		t.Fatal(err)
	}
	got := readPackedFile(t, output, "config.json")
	if got != "{\"name\":\"BlueSphere\",\"nested\":{\"enabled\":true}}" {
		t.Fatalf("unexpected compact JSON: %q", got)
	}
}

func TestBuildCanDisableJSONMinification(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "source")
	if err := os.MkdirAll(source, 0o755); err != nil {
		t.Fatal(err)
	}
	input := "{\n  \"name\": \"BlueSphere\"\n}\n"
	if err := os.WriteFile(filepath.Join(source, "config.json"), []byte(input), 0o644); err != nil {
		t.Fatal(err)
	}

	output := filepath.Join(root, "unmodified.pq")
	if err := build(source, output, packq.MetaData{}, false); err != nil {
		t.Fatal(err)
	}
	if got := readPackedFile(t, output, "config.json"); got != input {
		t.Fatalf("JSON was modified with minification disabled: %q", got)
	}
}

func TestBuildRejectsInvalidJSONWhenMinificationEnabled(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "source")
	if err := os.MkdirAll(source, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(source, "broken.json"), []byte("{invalid"), 0o644); err != nil {
		t.Fatal(err)
	}

	err := build(source, filepath.Join(root, "invalid.pq"), packq.MetaData{}, true)
	if err == nil {
		t.Fatal("expected invalid JSON to fail")
	}
}


func TestBuildCombinesGitignoreAndPQIgnore(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "source")
	if err := os.MkdirAll(source, 0o755); err != nil {
		t.Fatal(err)
	}

	files := map[string]string{
		".gitignore": "*.tmp\n",
		".pqignore":  "*.log\n*.tmp\n!important.tmp\n",
		"drop.tmp":   "ignored by gitignore",
		"drop.log":   "ignored by pqignore",
		"keep.txt":   "included",
		"important.tmp": "re-included by the later negation rule",
	}
	for name, content := range files {
		if err := os.WriteFile(filepath.Join(source, name), []byte(content), 0o644); err != nil {
			t.Fatal(err)
		}
	}

	output := filepath.Join(root, "combined.pq")
	if err := build(source, output, packq.MetaData{}, true); err != nil {
		t.Fatal(err)
	}

	archive, err := packq.ReadPQ(output)
	if err != nil {
		t.Fatal(err)
	}
	found := make(map[string]bool)
	for _, file := range archive.Files {
		found[file.Name] = true
	}
	for _, name := range []string{"keep.txt", "important.tmp"} {
		if !found[name] {
			t.Errorf("expected %q in archive", name)
		}
	}
	for _, name := range []string{"drop.tmp", "drop.log", ".gitignore", ".pqignore"} {
		if found[name] {
			t.Errorf("did not expect %q in archive", name)
		}
	}
}

func TestBuildPreservesIgnoreRuleOrderAcrossFiles(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "source")
	if err := os.MkdirAll(source, 0o755); err != nil {
		t.Fatal(err)
	}

	files := map[string]string{
		".gitignore":   "*.tmp\n!important.tmp\n",
		".pqignore":    "*.tmp\n",
		"important.tmp": "must be ignored by the later duplicate rule",
		"keep.txt":      "included",
	}
	for name, content := range files {
		if err := os.WriteFile(filepath.Join(source, name), []byte(content), 0o644); err != nil {
			t.Fatal(err)
		}
	}

	output := filepath.Join(root, "ordered-rules.pq")
	if err := build(source, output, packq.MetaData{}, true); err != nil {
		t.Fatal(err)
	}
	archive, err := packq.ReadPQ(output)
	if err != nil {
		t.Fatal(err)
	}
	found := make(map[string]bool)
	for _, file := range archive.Files {
		found[file.Name] = true
	}
	if found["important.tmp"] {
		t.Fatal("later duplicate rule in .pqignore must override earlier negation")
	}
	if !found["keep.txt"] {
		t.Fatal("expected keep.txt in archive")
	}
}

func TestBuildSupportsGlobstarAndNestedIgnoreScopes(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "source")
	for _, dir := range []string{"a/b/cache", "out", "nested"} {
		if err := os.MkdirAll(filepath.Join(source, dir), 0o755); err != nil {
			t.Fatal(err)
		}
	}

	files := map[string]string{
		".gitignore":         "**/cache/\nout/**\n!out/keep.txt\n*.log\n",
		"a/b/cache/data.bin": "ignored by recursive globstar",
		"out/drop.txt":       "ignored by out/**",
		"out/keep.txt":       "re-included by negation",
		"nested/.pqignore":   "!keep.log\n",
		"nested/keep.log":    "re-included by deeper scope",
		"nested/drop.log":    "still ignored by root rule",
		"ordinary.txt":       "included",
	}
	for name, content := range files {
		path := filepath.Join(source, filepath.FromSlash(name))
		if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
			t.Fatal(err)
		}
	}

	output := filepath.Join(root, "globstar.pq")
	if err := build(source, output, packq.MetaData{}, true); err != nil {
		t.Fatal(err)
	}
	archive, err := packq.ReadPQ(output)
	if err != nil {
		t.Fatal(err)
	}
	found := make(map[string]bool)
	for _, file := range archive.Files {
		found[file.Name] = true
	}
	for _, name := range []string{"out/keep.txt", "nested/keep.log", "ordinary.txt"} {
		if !found[name] {
			t.Errorf("expected %q in archive", name)
		}
	}
	for _, name := range []string{"a/b/cache/data.bin", "out/drop.txt", "nested/drop.log"} {
		if found[name] {
			t.Errorf("did not expect %q in archive", name)
		}
	}
}

func TestBuildSkipsGitMetadata(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "source")
	files := map[string]string{
		".git/HEAD":           "ref: refs/heads/main\n",
		"nested/.git/config":  "nested repository",
		"submodule/.git":      "gitdir: ../.git/modules/submodule\n",
		"nested/keep.txt":     "included",
		"submodule/keep.txt":  "included",
	}
	for name, content := range files {
		path := filepath.Join(source, filepath.FromSlash(name))
		if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
			t.Fatal(err)
		}
	}

	output := filepath.Join(root, "nogit.pq")
	if err := build(source, output, packq.MetaData{}, true); err != nil {
		t.Fatal(err)
	}
	archive, err := packq.ReadPQ(output)
	if err != nil {
		t.Fatal(err)
	}
	got := make(map[string]bool)
	for _, file := range archive.Files {
		got[file.Name] = true
	}
	if len(got) != 2 || !got["nested/keep.txt"] || !got["submodule/keep.txt"] {
		t.Fatalf("unexpected archive content: %v", got)
	}
}

func readPackedFile(t *testing.T, archivePath, name string) string {
	t.Helper()
	archive, err := packq.ReadPQ(archivePath)
	if err != nil {
		t.Fatal(err)
	}
	for _, file := range archive.Files {
		if file.Name != name {
			continue
		}
		data, err := file.Read()
		if err != nil {
			t.Fatal(err)
		}
		return string(data)
	}
	t.Fatalf("file %q not found in archive", name)
	return ""
}
