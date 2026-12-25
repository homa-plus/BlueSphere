// Package applydiff applies unified diffs and git diffs to in-memory files.
// Input and output are byte slices, so the package can be embedded in other
// tools without touching the filesystem.
package applydiff

import (
	"bytes"
	"errors"
	"fmt"
	"sort"
	"strconv"
	"strings"

	"github.com/bluekeyes/go-gitdiff/gitdiff"
)

// FilePatch describes the changes to one file inside a parsed patch.
// Names are relative paths with the conventional Git a/ and b/ prefixes removed.
type FilePatch struct {
	OldPath string
	NewPath string

	IsNew    bool
	IsDelete bool
	IsCopy   bool
	IsRename bool

	file *gitdiff.File
}

// Parse parses a unified diff or git diff and returns every file change in it.
// Unlike Apply, Parse accepts patches that contain changes to multiple files.
//
// For traditional unified diffs, the conventional a/ and b/ prefixes are
// removed when the patch uses them. Git diffs already have those prefixes
// removed by go-gitdiff.
func Parse(patch []byte) ([]*FilePatch, error) {
	patch = patchToLF(patch)
	files, _, err := gitdiff.Parse(bytes.NewReader(patch))
	if err != nil {
		return nil, fmt.Errorf("parse patch: %w", err)
	}
	if len(files) == 0 {
		return nil, errors.New("parse patch: no file changes found")
	}

	traditionalNames := [][2]string(nil)
	if !hasGitDiffHeaders(patch) {
		traditionalNames = traditionalFileNames(patch)
	}
	result := make([]*FilePatch, 0, len(files))
	for i, file := range files {
		oldPath, newPath := file.OldName, file.NewName
		if i < len(traditionalNames) {
			oldPath, newPath = traditionalNames[i][0], traditionalNames[i][1]
		}
		result = append(result, &FilePatch{
			OldPath:  oldPath,
			NewPath:  newPath,
			IsNew:    file.IsNew,
			IsDelete: file.IsDelete,
			IsCopy:   file.IsCopy,
			IsRename: file.IsRename,
			file:     file,
		})
	}
	return result, nil
}

// Apply applies a patch that describes changes to exactly one file to src and
// returns the resulting content. src is not modified.
//
// patch may be a unified diff (as produced by diff -u) or a git diff
// (git diff, git show, git format-patch), including binary patches.
// For a file creation, src may be empty; for a deletion, the result is empty.
//
// If src uses CRLF line endings throughout, the patch is matched against it
// as CRLF text and the result keeps CRLF, even if the patch uses LF. src is
// never copied for this; only the parsed patch is rewritten.
//
// If fragment positions are stale, Apply attempts an exact relocation: each
// fragment's complete old-side line sequence must occur exactly once in src
// (or already match at its declared position). Ambiguous, overlapping, and
// unanchored fragments remain conflicts; no fuzzy or semantic edits are made.
//
// If the patch still does not match src, the returned error wraps
// *gitdiff.Conflict. Options are passed through to gitdiff.Apply.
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
	return apply(src, files[0], opts...)
}

// Apply applies this file's part of a parsed patch to src.
func (p *FilePatch) Apply(src []byte) ([]byte, error) {
	if p == nil || p.file == nil {
		return nil, errors.New("apply patch: nil file patch")
	}
	return apply(src, p.file)
}

func apply(src []byte, f *gitdiff.File, opts ...gitdiff.ApplyOption) ([]byte, error) {
	if !f.IsBinary && isCRLF(src) {
		toCRLFFragments(f)
	}

	out, applyErr := applyFile(src, f, opts...)
	if applyErr == nil {
		return out, nil
	}
	if f.IsBinary || len(f.TextFragments) == 0 || !errors.Is(applyErr, &gitdiff.Conflict{}) {
		return nil, applyErr
	}

	if err := relocateTextFragments(src, f); err != nil {
		return nil, fmt.Errorf("%w (automatic relocation failed: %v)", applyErr, err)
	}

	out, err := applyFile(src, f, opts...)
	if err != nil {
		return nil, fmt.Errorf("apply patch after automatic relocation: %w", err)
	}
	return out, nil
}

func hasGitDiffHeaders(patch []byte) bool {
	for _, line := range strings.Split(string(patch), "\n") {
		if strings.HasPrefix(line, "diff --git ") {
			return true
		}
	}
	return false
}

func traditionalFileNames(patch []byte) [][2]string {
	lines := strings.Split(string(patch), "\n")
	var names [][2]string
	for i := 0; i+2 < len(lines); i++ {
		if !strings.HasPrefix(lines[i], "--- ") ||
			!strings.HasPrefix(lines[i+1], "+++ ") ||
			!strings.HasPrefix(lines[i+2], "@@ -") {
			continue
		}
		oldName, oldErr := parseTraditionalPath(strings.TrimPrefix(lines[i], "--- "))
		newName, newErr := parseTraditionalPath(strings.TrimPrefix(lines[i+1], "+++ "))
		if oldErr != nil || newErr != nil {
			continue
		}
		oldName = strings.TrimPrefix(oldName, "a/")
		newName = strings.TrimPrefix(newName, "b/")
		if oldName == "/dev/null" {
			oldName = ""
		}
		if newName == "/dev/null" {
			newName = ""
		}
		names = append(names, [2]string{oldName, newName})
	}
	return names
}

func parseTraditionalPath(value string) (string, error) {
	value = strings.TrimSuffix(value, "\r")
	if strings.HasPrefix(value, "\"") {
		for i := 1; i < len(value); i++ {
			if value[i] == '"' && value[i-1] != '\\' {
				return strconv.Unquote(value[:i+1])
			}
		}
		return "", errors.New("unterminated quoted filename")
	}
	if tab := strings.IndexByte(value, '\t'); tab >= 0 {
		value = value[:tab]
	}
	return value, nil
}

func applyFile(src []byte, f *gitdiff.File, opts ...gitdiff.ApplyOption) ([]byte, error) {
	var out bytes.Buffer
	if err := gitdiff.Apply(&out, bytes.NewReader(src), f, opts...); err != nil {
		return nil, err
	}
	return out.Bytes(), nil
}

type fragmentRelocation struct {
	fragment       *gitdiff.TextFragment
	originalStart  int64
	relocatedStart int64
	newPosition    int64
}

// relocateTextFragments moves only fragments whose complete old-side content
// can be located exactly and unambiguously in the source. All locations are
// calculated before mutating the parsed patch, so a failed relocation cannot
// leave it partially adjusted.
func relocateTextFragments(src []byte, f *gitdiff.File) error {
	source := splitSourceLines(src)
	relocations := make([]fragmentRelocation, 0, len(f.TextFragments))

	for i, fragment := range f.TextFragments {
		if err := fragment.Validate(); err != nil {
			return fmt.Errorf("fragment %d is invalid: %w", i+1, err)
		}
		if fragment.OldPosition <= 0 || fragment.OldLines == 0 {
			return fmt.Errorf("fragment %d has no old-side lines to anchor its position", i+1)
		}

		oldSide := make([][]byte, 0, fragment.OldLines)
		for _, line := range fragment.Lines {
			if line.Old() {
				oldSide = append(oldSide, []byte(line.Line))
			}
		}
		if int64(len(oldSide)) != fragment.OldLines {
			return fmt.Errorf("fragment %d old-side line count is inconsistent", i+1)
		}

		originalStart := fragment.OldPosition - 1
		relocatedStart := originalStart
		if !matchesLineSequenceAt(source, originalStart, oldSide) {
			matchStart, matchCount := findLineSequence(source, oldSide)
			switch matchCount {
			case 0:
				return fmt.Errorf("fragment %d old-side context was not found in the source", i+1)
			case 1:
				relocatedStart = matchStart
			default:
				return fmt.Errorf("fragment %d old-side context matches the source %d times; refusing ambiguous relocation", i+1, matchCount)
			}
		}

		delta := relocatedStart - originalStart
		newPosition := fragment.NewPosition
		if newPosition > 0 {
			const maxInt64 = int64(1<<63 - 1)
			if delta > 0 && newPosition > maxInt64-delta {
				return fmt.Errorf("fragment %d relocation overflows its new position", i+1)
			}
			newPosition += delta
			if newPosition <= 0 {
				return fmt.Errorf("fragment %d relocation produces an invalid new position", i+1)
			}
		}

		relocations = append(relocations, fragmentRelocation{
			fragment:       fragment,
			originalStart:  originalStart,
			relocatedStart: relocatedStart,
			newPosition:    newPosition,
		})
	}

	// Preserve the patch's original hunk order. A relocation that reorders or
	// overlaps hunks is unsafe even when each individual match is unique.
	sort.Slice(relocations, func(i, j int) bool {
		return relocations[i].originalStart < relocations[j].originalStart
	})
	var previousEnd int64
	for i, relocation := range relocations {
		if i > 0 && relocation.relocatedStart < previousEnd {
			return fmt.Errorf("fragment %d would overlap or reorder an earlier fragment", i+1)
		}
		previousEnd = relocation.relocatedStart + relocation.fragment.OldLines
	}

	for _, relocation := range relocations {
		relocation.fragment.OldPosition = relocation.relocatedStart + 1
		relocation.fragment.NewPosition = relocation.newPosition
	}
	return nil
}

// splitSourceLines preserves each line ending, including a final line without
// a newline, so comparisons use the exact bytes that gitdiff applies.
func splitSourceLines(src []byte) [][]byte {
	if len(src) == 0 {
		return nil
	}
	lines := bytes.SplitAfter(src, []byte{'\n'})
	if len(lines) > 0 && len(lines[len(lines)-1]) == 0 {
		lines = lines[:len(lines)-1]
	}
	return lines
}

func matchesLineSequenceAt(source [][]byte, start int64, sequence [][]byte) bool {
	if start < 0 || start > int64(len(source)) || int64(len(sequence)) > int64(len(source))-start {
		return false
	}
	offset := int(start)
	for i, line := range sequence {
		if !bytes.Equal(source[offset+i], line) {
			return false
		}
	}
	return true
}

// findLineSequence returns the first matching zero-based line position and the
// number of matches, stopping as soon as the result is known to be ambiguous.
func findLineSequence(source, sequence [][]byte) (int64, int) {
	if len(sequence) == 0 || len(sequence) > len(source) {
		return 0, 0
	}

	var first int64
	matches := 0
	for start := 0; start <= len(source)-len(sequence); start++ {
		if !bytes.Equal(source[start], sequence[0]) || !matchesLineSequenceAt(source, int64(start), sequence) {
			continue
		}
		if matches == 0 {
			first = int64(start)
		}
		matches++
		if matches > 1 {
			return first, matches
		}
	}
	return first, matches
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
