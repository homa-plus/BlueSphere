// Package applydiff applies a unified diff or git diff to an in-memory file.
// Input and output are byte slices, so it can be embedded in other tools
// without touching the filesystem.
package applydiff

import (
	"bytes"
	"errors"
	"fmt"

	"github.com/bluekeyes/go-gitdiff/gitdiff"
)

// Apply applies a patch that describes changes to exactly one file to src and
// returns the resulting content. src is not modified.
//
// patch may be a unified diff (as produced by `diff -u`) or a git diff
// (`git diff`, `git show`, `git format-patch`), including binary patches.
// For a file creation, src may be empty; for a deletion, the result is empty.
//
// If the patch does not match src, the returned error wraps *gitdiff.Conflict.
// Options are passed through to gitdiff.Apply.
func Apply(src, patch []byte, opts ...gitdiff.ApplyOption) ([]byte, error) {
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

	var out bytes.Buffer
	if err := gitdiff.Apply(&out, bytes.NewReader(src), files[0], opts...); err != nil {
		return nil, err
	}
	return out.Bytes(), nil
}
