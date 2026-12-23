package bt

import "time"

// laterTime возвращает более позднее из двух времён.
func laterTime(a, b time.Time) time.Time {
	if a.After(b) {
		return a
	}
	return b
}
