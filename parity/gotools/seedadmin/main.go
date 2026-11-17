// Command seedadmin adds a parity administrator and one long-lived session to a
// copy of a moss database, and prints them as JSON.
//
// It exists for the step-9 real-database comparison (plan 9.2.2): both servers
// run over the *same* copy, so the session this creates works against either of
// them, and nothing has to guess a password stored in the developer's database.
// It is a data-check tool, not part of moss.
package main

import (
	"context"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"os"
	"time"

	"github.com/kownip/moss/internal/accounts/users"
	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/db"
)

func main() {
	dsn := flag.String("db", "", "path to the SQLite database file")
	username := flag.String("username", "parity-check", "administrator to create or reuse")
	flag.Parse()
	if *dsn == "" {
		fmt.Fprintln(os.Stderr, "seedadmin: -db is required")
		os.Exit(2)
	}
	ctx := context.Background()
	database, err := db.Open(config.Config{DBDriver: "sqlite", DBDSN: *dsn})
	if err != nil {
		fail("open database", err)
	}
	defer database.Close()
	service := users.NewService(users.NewStore(database))
	user, err := service.ByUsername(ctx, *username)
	switch {
	case errors.Is(err, users.ErrNotFound):
		// The password is never used: the session below is what the check needs.
		user, err = service.Create(ctx, *username, "Parity Check", "parity-check-password", true)
		if err != nil {
			fail("create user", err)
		}
	case err != nil:
		fail("look up user", err)
	case !user.IsAdmin || user.Disabled:
		// The copy's own account may be disabled or not an administrator; this
		// check needs an admin session, and only a copy is changed.
		if err := service.SetAdmin(ctx, user.ID, true); err != nil {
			fail("promote user", err)
		}
		if user.Disabled {
			if err := service.SetDisabled(ctx, user.ID, false); err != nil {
				fail("enable user", err)
			}
		}
	}
	session, err := service.CreateSession(ctx, user.ID, 720*time.Hour)
	if err != nil {
		fail("create session", err)
	}
	out := map[string]string{
		"token":    session.Token,
		"user_id":  user.ID,
		"username": user.Username,
	}
	if err := json.NewEncoder(os.Stdout).Encode(out); err != nil {
		fail("write answer", err)
	}
}

func fail(what string, err error) {
	fmt.Fprintf(os.Stderr, "seedadmin: %s: %v\n", what, err)
	os.Exit(1)
}
