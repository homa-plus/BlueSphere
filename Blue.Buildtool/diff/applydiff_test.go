package applydiff

import (
	"errors"
	"strings"
	"testing"

	"github.com/bluekeyes/go-gitdiff/gitdiff"
)

func TestApplyUnified(t *testing.T) {
	src := []byte("one\ntwo\nthree\nfour\n")
	patch := []byte(`--- a/f.txt
+++ b/f.txt
@@ -1,4 +1,4 @@
 one
-two
+TWO
 three
-four
+FOUR
`)
	want := "one\nTWO\nthree\nFOUR\n"

	got, err := Apply(src, patch)
	if err != nil {
		t.Fatalf("Apply: %v", err)
	}
	if string(got) != want {
		t.Fatalf("got %q, want %q", got, want)
	}
	if string(src) != "one\ntwo\nthree\nfour\n" {
		t.Fatalf("src was modified: %q", src)
	}
}

func TestApplyGitMultipleHunks(t *testing.T) {
	src := []byte("a\nb\nc\nd\ne\nf\ng\nh\n")
	patch := []byte(`diff --git a/f b/f
index 1111111..2222222 100644
--- a/f
+++ b/f
@@ -1,3 +1,4 @@
 a
+a2
 b
 c
@@ -6,3 +7,2 @@
 f
-g
 h
`)
	want := "a\na2\nb\nc\nd\ne\nf\nh\n"

	got, err := Apply(src, patch)
	if err != nil {
		t.Fatalf("Apply: %v", err)
	}
	if string(got) != want {
		t.Fatalf("got %q, want %q", got, want)
	}
}

func TestApplyNoTrailingNewline(t *testing.T) {
	src := []byte("x\ny")
	patch := []byte(`--- a
+++ b
@@ -1,2 +1,2 @@
 x
-y
\ No newline at end of file
+z
\ No newline at end of file
`)
	got, err := Apply(src, patch)
	if err != nil {
		t.Fatalf("Apply: %v", err)
	}
	if string(got) != "x\nz" {
		t.Fatalf("got %q", got)
	}
}

func TestApplyConflict(t *testing.T) {
	src := []byte("completely\ndifferent\n")
	patch := []byte(`--- a
+++ b
@@ -1,2 +1,2 @@
 one
-two
+TWO
`)
	_, err := Apply(src, patch)
	if err == nil {
		t.Fatal("expected error")
	}
	var conflict *gitdiff.Conflict
	if !errors.As(err, &conflict) {
		t.Fatalf("expected *gitdiff.Conflict, got %T: %v", err, err)
	}
}

func TestApplyRejectsMultipleFiles(t *testing.T) {
	patch := []byte(`--- a/x
+++ b/x
@@ -1 +1 @@
-a
+b
--- a/y
+++ b/y
@@ -1 +1 @@
-c
+d
`)
	if _, err := Apply([]byte("a\n"), patch); err == nil {
		t.Fatal("expected error for multi-file patch")
	}
}

func TestApplyRejectsGarbage(t *testing.T) {
	if _, err := Apply([]byte("x\n"), []byte("not a patch")); err == nil {
		t.Fatal("expected error")
	}
}

func TestApplyNilSourceCreatesFile(t *testing.T) {
	patch := []byte(`--- /dev/null
+++ b/new.txt
@@ -0,0 +1,2 @@
+hello
+world
`)
	got, err := Apply(nil, patch)
	if err != nil {
		t.Fatalf("Apply: %v", err)
	}
	if string(got) != "hello\nworld\n" {
		t.Fatalf("got %q", got)
	}
}

func TestApplyLFPatchToCRLFSource(t *testing.T) {
	src := []byte("one\r\ntwo\r\nthree\r\nfour\r\n")
	patch := []byte(`--- a/f.txt
+++ b/f.txt
@@ -1,4 +1,4 @@
 one
-two
+TWO
 three
-four
+FOUR
`)
	want := "one\r\nTWO\r\nthree\r\nFOUR\r\n"

	got, err := Apply(src, patch)
	if err != nil {
		t.Fatalf("Apply: %v", err)
	}
	if string(got) != want {
		t.Fatalf("got %q, want %q", got, want)
	}
	if string(src) != "one\r\ntwo\r\nthree\r\nfour\r\n" {
		t.Fatalf("src was modified: %q", src)
	}
}

func TestApplyCRLFSourceNoTrailingNewline(t *testing.T) {
	src := []byte("x\r\ny")
	patch := []byte(`--- a
+++ b
@@ -1,2 +1,2 @@
 x
-y
\ No newline at end of file
+z
\ No newline at end of file
`)
	got, err := Apply(src, patch)
	if err != nil {
		t.Fatalf("Apply: %v", err)
	}
	if string(got) != "x\r\nz" {
		t.Fatalf("got %q", got)
	}
}

func TestApplyCRLFPatchToCRLFSource(t *testing.T) {
	src := []byte("one\r\ntwo\r\n")
	patch := []byte("--- a\r\n+++ b\r\n@@ -1,2 +1,2 @@\r\n one\r\n-two\r\n+TWO\r\n")
	want := "one\r\nTWO\r\n"

	got, err := Apply(src, patch)
	if err != nil {
		t.Fatalf("Apply: %v", err)
	}
	if string(got) != want {
		t.Fatalf("got %q, want %q", got, want)
	}
}

func TestApplyCRLFPatchToLFSource(t *testing.T) {
	src := []byte("one\ntwo\nthree\n")
	patch := []byte("--- a\r\n+++ b\r\n@@ -1,3 +1,3 @@\r\n one\r\n-two\r\n+TWO\r\n three\r\n")
	want := "one\nTWO\nthree\n"

	got, err := Apply(src, patch)
	if err != nil {
		t.Fatalf("Apply: %v", err)
	}
	if string(got) != want {
		t.Fatalf("got %q, want %q", got, want)
	}
}

func TestApplyLFSourceUnchanged(t *testing.T) {
	src := []byte("one\ntwo\n")
	patch := []byte(`--- a
+++ b
@@ -1,2 +1,2 @@
 one
-two
+TWO
`)
	got, err := Apply(src, patch)
	if err != nil {
		t.Fatalf("Apply: %v", err)
	}
	if string(got) != "one\nTWO\n" {
		t.Fatalf("got %q", got)
	}
}

func TestApplyMixedEndingsStillConflict(t *testing.T) {
	src := []byte("one\r\ntwo\nthree\r\n")
	patch := []byte(`--- a
+++ b
@@ -1,3 +1,3 @@
 one
-two
+TWO
 three
`)
	_, err := Apply(src, patch)
	var conflict *gitdiff.Conflict
	if !errors.As(err, &conflict) {
		t.Fatalf("expected *gitdiff.Conflict, got %T: %v", err, err)
	}
}


func TestApplyRelocatesShiftedMultipleHunks(t *testing.T) {
	src := []byte("header-a\nheader-b\none\ntwo\nthree\nfour\nfive\nsix\nmid-a\nmid-b\nmid-c\nseven\neight\nnine\nten\n")
	srcBefore := string(src)
	patch := []byte(`--- a/f.txt
+++ b/f.txt
@@ -2,3 +2,3 @@
 two
-three
+THREE
 four
@@ -8,3 +8,3 @@
 eight
-nine
+NINE
 ten
`)
	want := "header-a\nheader-b\none\ntwo\nTHREE\nfour\nfive\nsix\nmid-a\nmid-b\nmid-c\nseven\neight\nNINE\nten\n"

	got, err := Apply(src, patch)
	if err != nil {
		t.Fatalf("Apply: %v", err)
	}
	if string(got) != want {
		t.Fatalf("got %q, want %q", got, want)
	}
	if string(src) != srcBefore {
		t.Fatalf("source was modified: %q", src)
	}
}

func TestApplyRelocationRejectsAmbiguousMatch(t *testing.T) {
	src := []byte("prefix\nctx\nold\nsuffix\nmiddle\nctx\nold\nsuffix\n")
	patch := []byte(`--- a/f.txt
+++ b/f.txt
@@ -1,3 +1,3 @@
 ctx
-old
+new
 suffix
`)

	_, err := Apply(src, patch)
	if err == nil {
		t.Fatal("expected an ambiguous relocation error")
	}
	var conflict *gitdiff.Conflict
	if !errors.As(err, &conflict) {
		t.Fatalf("expected *gitdiff.Conflict, got %T: %v", err, err)
	}
	if !strings.Contains(err.Error(), "ambiguous relocation") {
		t.Fatalf("expected an ambiguity diagnostic, got %v", err)
	}
}

func TestApplyRelocationRejectsUnanchoredInsertionHunk(t *testing.T) {
	src := []byte("header\nextra\none\ntwo\nthree\n")
	patch := []byte(`--- a/f.txt
+++ b/f.txt
@@ -1,0 +2 @@
+inserted
@@ -3,2 +4,2 @@
-two
+TWO
 three
`)

	_, err := Apply(src, patch)
	if err == nil {
		t.Fatal("expected an unanchored relocation error")
	}
	var conflict *gitdiff.Conflict
	if !errors.As(err, &conflict) {
		t.Fatalf("expected *gitdiff.Conflict, got %T: %v", err, err)
	}
	if !strings.Contains(err.Error(), "no old-side lines to anchor") {
		t.Fatalf("expected an unanchored-hunk diagnostic, got %v", err)
	}
}


func TestApplyRelocatesCRLFSource(t *testing.T) {
	src := []byte("header\r\none\r\ntwo\r\nthree\r\nfour\r\n")
	patch := []byte(`--- a/f.txt
+++ b/f.txt
@@ -2,3 +2,3 @@
 two
-three
+THREE
 four
`)
	want := "header\r\none\r\ntwo\r\nTHREE\r\nfour\r\n"

	got, err := Apply(src, patch)
	if err != nil {
		t.Fatalf("Apply: %v", err)
	}
	if string(got) != want {
		t.Fatalf("got %q, want %q", got, want)
	}
}


func TestParseMultipleGitFilesAndApply(t *testing.T) {
	patch := []byte(`diff --git a/src/main.txt b/src/main.txt
index 1111111..2222222 100644
--- a/src/main.txt
+++ b/src/main.txt
@@ -1 +1 @@
-before
+after
diff --git a/config/feature.cfg b/config/feature.cfg
index 3333333..4444444 100644
--- a/config/feature.cfg
+++ b/config/feature.cfg
@@ -1 +1 @@
-disabled
+enabled
`)
	files, err := Parse(patch)
	if err != nil {
		t.Fatalf("Parse: %v", err)
	}
	if len(files) != 2 {
		t.Fatalf("got %d file patches, want 2", len(files))
	}
	if files[0].OldPath != "src/main.txt" || files[0].NewPath != "src/main.txt" {
		t.Fatalf("unexpected first paths: %q -> %q", files[0].OldPath, files[0].NewPath)
	}
	if files[1].OldPath != "config/feature.cfg" || files[1].NewPath != "config/feature.cfg" {
		t.Fatalf("unexpected second paths: %q -> %q", files[1].OldPath, files[1].NewPath)
	}

	got, err := files[0].Apply([]byte("before\n"))
	if err != nil {
		t.Fatalf("apply first file: %v", err)
	}
	if string(got) != "after\n" {
		t.Fatalf("first result = %q", got)
	}
	got, err = files[1].Apply([]byte("disabled\n"))
	if err != nil {
		t.Fatalf("apply second file: %v", err)
	}
	if string(got) != "enabled\n" {
		t.Fatalf("second result = %q", got)
	}
}

func TestParseTraditionalUnifiedPathsAndFileOperations(t *testing.T) {
	patch := []byte(`--- a/src/old.txt
+++ b/src/renamed.txt
@@ -1 +1 @@
-old
+diff --git a/not-a-patch b/not-a-patch
--- /dev/null
+++ b/generated/new.txt
@@ -0,0 +1 @@
+created
--- a/obsolete.txt
+++ /dev/null
@@ -1 +0,0 @@
-obsolete
`)
	files, err := Parse(patch)
	if err != nil {
		t.Fatalf("Parse: %v", err)
	}
	if len(files) != 3 {
		t.Fatalf("got %d file patches, want 3", len(files))
	}
	if files[0].OldPath != "src/old.txt" || files[0].NewPath != "src/renamed.txt" {
		t.Fatalf("unexpected rename paths: %q -> %q", files[0].OldPath, files[0].NewPath)
	}
	if files[1].NewPath != "generated/new.txt" || !files[1].IsNew {
		t.Fatalf("unexpected creation: %#v", files[1])
	}
	if files[2].OldPath != "obsolete.txt" || !files[2].IsDelete {
		t.Fatalf("unexpected deletion: %#v", files[2])
	}
}
