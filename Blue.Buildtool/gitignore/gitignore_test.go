package gitignore

import "testing"

func TestLaterDuplicateRuleOverridesNegation(t *testing.T) {
	g, err := New([]byte("*.tmp\n!important.tmp\n*.tmp\n"))
	if err != nil {
		t.Fatal(err)
	}
	if !g.Match("important.tmp", false) {
		t.Fatal("later positive rule must re-ignore the file")
	}
}

func TestGlobstarAndDirectoryContents(t *testing.T) {
	g, err := New([]byte("**/cache/\nout/**\n!out/keep.txt\n"))
	if err != nil {
		t.Fatal(err)
	}
	for _, name := range []string{"cache", "a/cache", "a/b/cache"} {
		if !g.Match(name, true) {
			t.Errorf("expected directory %q to be ignored", name)
		}
	}
	if !g.Match("a/b/cache/data.bin", false) {
		t.Fatal("directory-only pattern must ignore directory contents")
	}
	if g.Match("out", true) {
		t.Fatal("trailing /** must not ignore the directory itself")
	}
	if g.Match("out/keep.txt", false) {
		t.Fatal("later negation should re-include a file under a non-ignored directory")
	}
	if !g.Match("out/drop.txt", false) {
		t.Fatal("out/** should ignore other files")
	}
}

func TestAnchoredAndUnanchoredPatterns(t *testing.T) {
	g, err := New([]byte("/root.txt\n*.log\n"))
	if err != nil {
		t.Fatal(err)
	}
	if !g.Match("root.txt", false) {
		t.Fatal("anchored root file should match")
	}
	if g.Match("nested/root.txt", false) {
		t.Fatal("anchored rule must not match nested file")
	}
	if !g.Match("nested/app.log", false) {
		t.Fatal("unanchored name pattern should match nested file")
	}
}

func TestEscapedTrailingSpace(t *testing.T) {
	g, err := New([]byte("name\\ \n"))
	if err != nil {
		t.Fatal(err)
	}
	if !g.Match("name ", false) {
		t.Fatal("escaped trailing space should remain part of the pattern")
	}
	if g.Match("name", false) {
		t.Fatal("space-sensitive pattern must not match without the space")
	}
}
