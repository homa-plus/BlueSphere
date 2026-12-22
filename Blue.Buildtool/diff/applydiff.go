// Package applydiff applies a unified diff or git diff to an in-memory file.
// Input and output are byte slices, so it can be embedded in other tools
// without touching the filesystem.
package applydiff

import (
	"bytes"
	"errors"
	"fmt"
	"strings"

	"github.com/bluekeyes/go-gitdiff/gitdiff"
)

// Apply applies a patch that describes changes to exactly one file to src and
// returns the resulting content. src is not modified.
//
// patch may be a unified diff (as produced by `diff -u`) or a git diff
// (`git diff`, `git show`, `git format-patch`), including binary patches.
// For a file creation, src may be empty; for a deletion, the result is empty.
//
// If src uses CRLF line endings throughout, the patch is matched against it
// as CRLF text and the result keeps CRLF, even if the patch uses LF. src is
// never copied for this; only the parsed patch is rewritten.
//
// If the patch does not match src, the returned error wraps *gitdiff.Conflict.
// Options are passed through to gitdiff.Apply.
func Apply(src, patch []byte, opts ...gitdiff.ApplyOption) ([]byte, error) {
	patch = patchToLF(patch)
	files, _, err := gitdiff.Parse(bytes.NewReader(patch))
	if err != nil {
		return nil, fmt.Errorf("parse patch: %w", err)
	}
	switch len(files) {
	case 0:
		return nil, errors.New("parse patch: no file changes found")
	case 1:
	default:
		return nil, fmt.Errorf("parse patch: expected changes to 1 file, got %d", len(files))
	}
	f := files[0]

	if !f.IsBinary && isCRLF(src) {
		toCRLFFragments(f)
	}

	var out bytes.Buffer
	if err := gitdiff.Apply(&out, bytes.NewReader(src), f, opts...); err != nil {
		return nil, err
	}
	return out.Bytes(), nil
}

// patchToLF returns patch with CRLF line breaks changed to LF. A patch saved
// with CRLF (for example by a Windows checkout with autocrlf) would otherwise
// never match an LF source. patch is returned as is when it has no CRLF.
func patchToLF(patch []byte) []byte {
	if !bytes.Contains(patch, []byte("\r\n")) {
		return patch
	}
	return bytes.ReplaceAll(patch, []byte("\r\n"), []byte("\n"))
}

// isCRLF reports whether src has at least one line break and every '\n' in
// src is preceded by '\r'. It only scans src and does not copy it.
func isCRLF(src []byte) bool {
	found := false
	for i := 0; ; {
		j := bytes.IndexByte(src[i:], '\n')
		if j < 0 {
			return found
		}
		j += i
		if j == 0 || src[j-1] != '\r' {
			return false
		}
		found = true
		i = j + 1
	}
}

// toCRLFFragments changes every LF line break in f's text fragments to CRLF.
// Lines without a line break (the last line of a file with no trailing
// newline) are left as they are, and so are lines that already end in CRLF.
func toCRLFFragments(f *gitdiff.File) {
	for _, frag := range f.TextFragments {
		for i := range frag.Lines {
			line := &frag.Lines[i]
			if strings.HasSuffix(line.Line, "\n") && !strings.HasSuffix(line.Line, "\r\n") {
				line.Line = strings.TrimSuffix(line.Line, "\n") + "\r\n"
			}
		}
	}
}
