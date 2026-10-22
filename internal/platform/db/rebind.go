package db

import (
	"database/sql"
	"strconv"
	"strings"

	"github.com/jackc/pgx/v5/stdlib"
)

// Rebind rewrites ? placeholders to $1, $2, ... when database is Postgres, so
// queries can be written once. The query must not contain a literal ?.
func Rebind(database *sql.DB, query string) string {
	if _, ok := database.Driver().(*stdlib.Driver); !ok {
		return query
	}
	var b strings.Builder
	n := 0
	for i := 0; i < len(query); i++ {
		if query[i] != '?' {
			b.WriteByte(query[i])
			continue
		}
		n++
		b.WriteByte('$')
		b.WriteString(strconv.Itoa(n))
	}
	return b.String()
}
