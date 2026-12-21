package main

import (
	"bufio"
	"flag"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"

	"github.com/bluekeyes/go-gitdiff/gitdiff"
)

var hunkHeader = regexp.MustCompile(`^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@(?:.*)$`)

type validationError struct {
	line int
	msg  string
}

func (e validationError) Error() string {
	return fmt.Sprintf("line %d: %s", e.line, e.msg)
}

func main() {
	root := flag.String("src", ".", "Directory to scan recursively for .diff and .patch files")
	flag.Parse()

	files, err := collect(*root)
	if err != nil {
		fmt.Fprintln(os.Stderr, "diff_validate:", err)
		os.Exit(1)
	}
	if len(files) == 0 {
		fmt.Fprintln(os.Stderr, "diff_validate: no .diff or .patch files found")
		os.Exit(1)
	}

	passed, failed := 0, 0
	for _, path := range files {
		err := validateFile(path)
		if err != nil {
			failed++
			fmt.Printf("[ERROR] %s: %v\n", path, err)
		} else {
			passed++
			fmt.Printf("[OK] %s\n", path)
		}
	}

	fmt.Printf("\nResult: %d passed, %d failed (%d checked)\n", passed, failed, len(files))
	if failed != 0 {
		os.Exit(1)
	}
}

func collect(root string) ([]string, error) {
	info, err := os.Stat(root)
	if err != nil {
		return nil, fmt.Errorf("source: %w", err)
	}
	if !info.IsDir() {
		return nil, fmt.Errorf("source is not a directory: %s", root)
	}

	var files []string
	err = filepath.WalkDir(root, func(path string, entry os.DirEntry, walkErr error) error {
		if walkErr != nil {
			return walkErr
		}
		if entry.IsDir() {
			return nil
		}
		ext := strings.ToLower(filepath.Ext(path))
		if ext == ".diff" || ext == ".patch" {
			files = append(files, path)
		}
		return nil
	})
	return files, err
}

func validateFile(path string) error {
	data, err := os.ReadFile(path)
	if err != nil {
		return fmt.Errorf("read: %w", err)
	}
	if err := validateHunks(data); err != nil {
		return err
	}
	if _, _, err := gitdiff.Parse(strings.NewReader(string(data))); err != nil {
		return fmt.Errorf("parse patch: %w", err)
	}
	return nil
}

// validateHunks checks the old/new line counters before handing the patch to
// go-gitdiff. This produces a useful location instead of a downstream parser
// error after a malformed hunk has desynchronized the parser.
func validateHunks(data []byte) error {
	scanner := bufio.NewScanner(strings.NewReader(string(data)))
	scanner.Buffer(make([]byte, 64*1024), 16*1024*1024)

	type sourceLine struct {
		number int
		text   string
	}
	var lines []sourceLine
	lineNo := 0
	for scanner.Scan() {
		lineNo++
		lines = append(lines, sourceLine{number: lineNo, text: scanner.Text()})
	}
	if err := scanner.Err(); err != nil {
		return fmt.Errorf("read lines: %w", err)
	}

	hunkNo := 0
	for i := 0; i < len(lines); i++ {
		line := lines[i]
		if !strings.HasPrefix(line.text, "@@") {
			continue
		}
		match := hunkHeader.FindStringSubmatch(line.text)
		if match == nil {
			return validationError{line: line.number, msg: "invalid hunk header"}
		}
		hunkNo++
		oldExpected, err := parseCount(match[2])
		if err != nil {
			return validationError{line: line.number, msg: "invalid old line count"}
		}
		newExpected, err := parseCount(match[4])
		if err != nil {
			return validationError{line: line.number, msg: "invalid new line count"}
		}

		oldActual, newActual := 0, 0
		for j := i + 1; j < len(lines); j++ {
			content := lines[j].text
			if strings.HasPrefix(content, "@@") || strings.HasPrefix(content, "diff --git ") {
				break
			}
			// A plain unified diff may start the next file with --- / +++.
			if strings.HasPrefix(content, "--- ") && j+1 < len(lines) && strings.HasPrefix(lines[j+1].text, "+++ ") {
				break
			}
			if content == "\\ No newline at end of file" {
				continue
			}
			if content == "" {
				return validationError{line: lines[j].number, msg: fmt.Sprintf("hunk %d: empty line without a diff prefix", hunkNo)}
			}
			switch content[0] {
			case ' ':
				oldActual++
				newActual++
			case '-':
				oldActual++
			case '+':
				newActual++
			default:
				return validationError{line: lines[j].number, msg: fmt.Sprintf("hunk %d: invalid line prefix %q", hunkNo, content[0])}
			}
		}
		if oldActual != oldExpected || newActual != newExpected {
			return validationError{
				line: line.number,
				msg: fmt.Sprintf("hunk %d: expected %d old / %d new lines, found %d old / %d new",
					hunkNo, oldExpected, newExpected, oldActual, newActual),
			}
		}
	}

	return nil
}

func parseCount(value string) (int, error) {
	if value == "" {
		return 1, nil
	}
	return strconv.Atoi(value)
}
