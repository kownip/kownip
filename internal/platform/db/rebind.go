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
	if !IsPostgres(database) {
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

// IsPostgres reports whether database talks to Postgres rather than SQLite.
// Queries are written for both; use this only where the dialects really differ.
func IsPostgres(database *sql.DB) bool {
	_, ok := database.Driver().(*stdlib.Driver)
	return ok
}
