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
