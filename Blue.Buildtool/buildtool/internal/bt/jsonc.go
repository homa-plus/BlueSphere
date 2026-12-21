// Package bt содержит логику оркестратора Blue.Buildtool. Пакет не зависит от
// сторонних модулей, поэтому его можно собирать и тестировать отдельно.
package bt

import (
	"bytes"
	"encoding/json"
	"fmt"
	"strings"
)

// Конфигурация и манифесты читаются в «мягком» JSON:
//   - комментарии // и /* */ игнорируются;
//   - пояснение в круглых скобках (варианты ...) игнорируется;
//   - ключи и простые значения можно писать без кавычек;
//   - запятую между элементами на разных строках и запятую перед } или ] можно опускать.
//
// Текст приводится к строгому JSON и разбирается encoding/json.

type tokKind int

const (
	tokString tokKind = iota
	tokWord
	tokPunct
)

type token struct {
	kind    tokKind
	text    string
	newline bool // перед токеном есть перевод строки
}

func isWordByte(c byte) bool {
	return c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c >= '0' && c <= '9' ||
		c == '_' || c == '-' || c == '.' || c == '+' || c >= 0x80
}

func lex(src []byte) ([]token, error) {
	var toks []token
	newline := false
	add := func(kind tokKind, text string) {
		toks = append(toks, token{kind: kind, text: text, newline: newline})
		newline = false
	}

	n := len(src)
	for i := 0; i < n; {
		c := src[i]
		switch {
		case c == '\n':
			newline = true
			i++
		case c == ' ' || c == '\t' || c == '\r':
			i++
		case c == '/' && i+1 < n && src[i+1] == '/':
			for i < n && src[i] != '\n' {
				i++
			}
		case c == '/' && i+1 < n && src[i+1] == '*':
			end := bytes.Index(src[i+2:], []byte("*/"))
			if end < 0 {
				return nil, fmt.Errorf("незакрытый комментарий на смещении %d", i)
			}
			stop := i + 2 + end + 2
			if bytes.IndexByte(src[i:stop], '\n') >= 0 {
				newline = true
			}
			i = stop
		case c == '(':
			start, depth := i, 0
			for i < n {
				ch := src[i]
				i++
				if ch == '\n' {
					newline = true
				}
				if ch == '(' {
					depth++
				} else if ch == ')' {
					depth--
					if depth == 0 {
						break
					}
				}
			}
			if depth != 0 {
				return nil, fmt.Errorf("незакрытая скобка на смещении %d", start)
			}
		case c == '"':
			j := i + 1
			for j < n && src[j] != '"' {
				if src[j] == '\n' {
					return nil, fmt.Errorf("строка без закрывающей кавычки на смещении %d", i)
				}
				if src[j] == '\\' {
					j++
				}
				j++
			}
			if j >= n {
				return nil, fmt.Errorf("строка без закрывающей кавычки на смещении %d", i)
			}
			var s string
			if err := json.Unmarshal(src[i:j+1], &s); err != nil {
				return nil, fmt.Errorf("строка на смещении %d: %w", i, err)
			}
			add(tokString, s)
			i = j + 1
		case strings.IndexByte("{}[]:,", c) >= 0:
			add(tokPunct, string(c))
			i++
		case isWordByte(c):
			j := i
			for j < n && isWordByte(src[j]) {
				j++
			}
			add(tokWord, string(src[i:j]))
			i = j
		default:
			return nil, fmt.Errorf("неожиданный символ %q на смещении %d", c, i)
		}
	}
	return toks, nil
}

func isValueEnd(t token) bool {
	switch t.kind {
	case tokString, tokWord:
		return true
	case tokPunct:
		return t.text == "}" || t.text == "]"
	}
	return false
}

func isValueStart(t token) bool {
	switch t.kind {
	case tokString, tokWord:
		return true
	case tokPunct:
		return t.text == "{" || t.text == "["
	}
	return false
}

func isJSONLiteral(w string) bool {
	switch w {
	case "true", "false", "null":
		return true
	}
	if w == "" {
		return false
	}
	if c := w[0]; c == '-' || c >= '0' && c <= '9' {
		return json.Valid([]byte(w))
	}
	return false
}

func quoteJSON(s string) string {
	b, _ := json.Marshal(s)
	return string(b)
}

// toStrictJSON переводит мягкий JSON в строгий.
func toStrictJSON(src []byte) ([]byte, error) {
	toks, err := lex(src)
	if err != nil {
		return nil, err
	}

	var out []string
	var prev *token
	for i := range toks {
		t := toks[i]
		if t.newline && prev != nil && isValueEnd(*prev) && isValueStart(t) {
			out = append(out, ",")
		}
		prev = &toks[i]

		switch t.kind {
		case tokString:
			out = append(out, quoteJSON(t.text))
		case tokWord:
			isKey := i+1 < len(toks) && toks[i+1].kind == tokPunct && toks[i+1].text == ":"
			if !isKey && isJSONLiteral(t.text) {
				out = append(out, t.text)
			} else {
				out = append(out, quoteJSON(t.text))
			}
		case tokPunct:
			switch t.text {
			case "}", "]":
				if n := len(out); n > 0 && out[n-1] == "," {
					out = out[:n-1]
				}
				out = append(out, t.text)
			case ",":
				if n := len(out); n == 0 || out[n-1] == "," || out[n-1] == "{" || out[n-1] == "[" || out[n-1] == ":" {
					continue // лишняя запятая
				}
				out = append(out, ",")
			default:
				out = append(out, t.text)
			}
		}
	}
	return []byte(strings.Join(out, " ")), nil
}

// ParseLenient разбирает мягкий JSON (см. описание выше) в v.
func ParseLenient(src []byte, v any) error {
	js, err := toStrictJSON(src)
	if err != nil {
		return err
	}
	if err := json.Unmarshal(js, v); err != nil {
		return fmt.Errorf("разбор: %w", err)
	}
	return nil
}
