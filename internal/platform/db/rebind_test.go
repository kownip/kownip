package db

import (
	"database/sql"
	"testing"
)

func TestRebind(t *testing.T) {
	const query = "SELECT a FROM t WHERE b = ? AND c = ?"
	tests := []struct {
		driver, dsn, want string
	}{
		{"sqlite", ":memory:", query},
		{"pgx", "postgres://user@localhost/none", "SELECT a FROM t WHERE b = $1 AND c = $2"},
	}
	for _, tc := range tests {
		t.Run(tc.driver, func(t *testing.T) {
			// sql.Open does not connect, so no server is needed.
			database, err := sql.Open(tc.driver, tc.dsn)
			if err != nil {
				t.Fatal(err)
			}
			defer database.Close()
			if got := Rebind(database, query); got != tc.want {
				t.Errorf("Rebind = %q, want %q", got, tc.want)
			}
		})
	}
}
