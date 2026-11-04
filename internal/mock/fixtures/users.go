package fixtures

import (
	"sort"
	"time"
)

// User is the wire shape of an account in /api/v1/admin/users.
type User struct {
	ID          string    `json:"id"`
	Username    string    `json:"username"`
	DisplayName string    `json:"display_name"`
	IsAdmin     bool      `json:"is_admin"`
	Disabled    bool      `json:"disabled"`
	CreatedAt   time.Time `json:"created_at"`
	UpdatedAt   time.Time `json:"updated_at"`
}

// Role is the wire shape of /api/v1/admin/roles.
type Role struct {
	ID        string    `json:"id"`
	Name      string    `json:"name"`
	CreatedAt time.Time `json:"created_at"`
}

// Accounts is the fake user directory: users, roles, who holds which role and
// which roles and users may see which library.
type Accounts struct {
	Users []User
	Roles []Role
	// UserRoles maps a user id to its role ids.
	UserRoles map[string][]string
	// LastSeen maps a user id to when it last signed in. A missing key is a
	// user who never did.
	LastSeen map[string]time.Time
	// LibraryRoles and LibraryUsers map a library id to the roles and users
	// granted it.
	LibraryRoles map[string][]string
	LibraryUsers map[string][]string
}

// AdminUserID is the id of the administrator the mock signs in as by default.
const AdminUserID = "mock-user"

// seedAccounts builds the standard cast. It takes no random numbers, so it
// does not move the seeded catalog.
//
//	alice  administrator
//	bob    role "family": every library
//	carol  role "kids": the first library only
//	dave   disabled; role "family"
//	erin   no role, a direct grant on the last library
func (s *State) seedAccounts() {
	base := time.Date(2024, time.January, 1, 9, 0, 0, 0, time.UTC)
	user := func(i int, id, name, display string, admin, disabled bool) User {
		at := base.Add(time.Duration(i) * time.Hour)
		return User{ID: id, Username: name, DisplayName: display, IsAdmin: admin, Disabled: disabled, CreatedAt: at, UpdatedAt: at}
	}
	a := &s.Accounts
	a.Users = []User{
		user(0, AdminUserID, "alice", "Alice", true, false),
		user(1, "mock-user-bob", "bob", "Bob", false, false),
		user(2, "mock-user-carol", "carol", "Carol", false, false),
		user(3, "mock-user-dave", "dave", "Dave", false, true),
		user(4, "mock-user-erin", "erin", "Erin", false, false),
	}
	a.Roles = []Role{
		{ID: "mock-role-family", Name: "family", CreatedAt: base},
		{ID: "mock-role-kids", Name: "kids", CreatedAt: base},
	}
	a.UserRoles = map[string][]string{
		"mock-user-bob":   {"mock-role-family"},
		"mock-user-carol": {"mock-role-kids"},
		"mock-user-dave":  {"mock-role-family"},
	}
	a.LastSeen = map[string]time.Time{
		AdminUserID:      base.Add(72 * time.Hour),
		"mock-user-bob":  base.Add(30 * time.Hour),
		"mock-user-dave": base.Add(5 * time.Hour),
	}
	a.LibraryRoles = map[string][]string{}
	a.LibraryUsers = map[string][]string{}
	for i, lib := range s.Libraries {
		a.LibraryRoles[lib.ID] = []string{"mock-role-family"}
		if i == 0 {
			a.LibraryRoles[lib.ID] = []string{"mock-role-family", "mock-role-kids"}
		}
		if i == len(s.Libraries)-1 {
			a.LibraryUsers[lib.ID] = []string{"mock-user-erin"}
		}
	}
	for _, ids := range a.LibraryRoles {
		sort.Strings(ids)
	}
}

// UserByID returns the user with that id.
func (a *Accounts) UserByID(id string) (*User, bool) {
	for i := range a.Users {
		if a.Users[i].ID == id {
			return &a.Users[i], true
		}
	}
	return nil, false
}

// UserByName returns the user with that username.
func (a *Accounts) UserByName(name string) (*User, bool) {
	for i := range a.Users {
		if a.Users[i].Username == name {
			return &a.Users[i], true
		}
	}
	return nil, false
}

// RoleByID returns the role with that id.
func (a *Accounts) RoleByID(id string) (*Role, bool) {
	for i := range a.Roles {
		if a.Roles[i].ID == id {
			return &a.Roles[i], true
		}
	}
	return nil, false
}

// CanSee reports whether the enabled user may see the library: administrators
// always, others through a role grant or a direct grant. Unknown or disabled
// users see nothing.
func (s *State) CanSee(userID, libraryID string) bool {
	u, ok := s.UserByID(userID)
	if !ok || u.Disabled {
		return false
	}
	if u.IsAdmin {
		return true
	}
	for _, id := range s.LibraryUsers[libraryID] {
		if id == userID {
			return true
		}
	}
	held := map[string]bool{}
	for _, id := range s.UserRoles[userID] {
		held[id] = true
	}
	for _, id := range s.LibraryRoles[libraryID] {
		if held[id] {
			return true
		}
	}
	return false
}

// LibraryOfItem returns the library of a movie, series, season or episode.
func (s *State) LibraryOfItem(id string) (string, bool) {
	switch {
	case s.MovieByID[id] != nil:
		return s.MovieByID[id].LibraryID, true
	case s.SeriesByID[id] != nil:
		return s.SeriesByID[id].LibraryID, true
	case s.SeasonByID[id] != nil:
		if ser := s.SeriesByID[s.SeasonByID[id].SeriesID]; ser != nil {
			return ser.LibraryID, true
		}
	case s.EpisodeByID[id] != nil:
		return s.EpisodeByID[id].LibraryID, true
	}
	return "", false
}
