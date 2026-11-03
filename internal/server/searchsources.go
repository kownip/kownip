package server

import (
	"context"

	"github.com/kownip/moss/internal/accounts/preferences"
	"github.com/kownip/moss/internal/admin/adminsearch"
	"github.com/kownip/moss/internal/app"
	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/registry"
)

// userSettingEntries is the user settings registry as search entries, for
// the in-app search (kind "setting").
func userSettingEntries() []registry.Entry {
	out := make([]registry.Entry, 0, len(preferences.Registry))
	for _, s := range preferences.Registry {
		out = append(out, registry.Entry{Kind: "setting", Name: s.Name, Label: s.Label, Description: s.Description, Page: s.Page})
	}
	return out
}

// adminSearchSources wires the admin search to the admin settings and pages
// registries, the catalog's files, the accounts and the job runner.
func adminSearchSources(a *app.App) adminsearch.Sources {
	var settingEntries []registry.Entry
	for _, s := range config.Settings() {
		settingEntries = append(settingEntries, registry.Entry{Kind: "setting", Name: s.Name, Label: s.Label,
			Description: s.Description, Page: s.Page})
	}
	return adminsearch.Sources{
		Settings: settingEntries,
		Pages:    adminsearch.Pages,
		Files: func(ctx context.Context, q string, limit int) ([]adminsearch.File, error) {
			matches, err := a.Store.SearchFiles(ctx, q, limit)
			if err != nil {
				return nil, err
			}
			out := make([]adminsearch.File, 0, len(matches))
			for _, m := range matches {
				out = append(out, adminsearch.File{ID: m.ID, LibraryID: m.LibraryID, LibraryName: m.LibraryName,
					Path: m.RelPath, OwnerKind: m.OwnerKind, OwnerID: m.OwnerID, Removed: m.Removed})
			}
			return out, nil
		},
		Users: func(ctx context.Context) ([]adminsearch.User, error) {
			users, err := a.Users.List(ctx)
			if err != nil {
				return nil, err
			}
			out := make([]adminsearch.User, 0, len(users))
			for _, u := range users {
				out = append(out, adminsearch.User{ID: u.ID, Username: u.Username, DisplayName: u.DisplayName,
					IsAdmin: u.IsAdmin, Disabled: u.Disabled})
			}
			return out, nil
		},
		Roles: func(ctx context.Context) ([]adminsearch.Role, error) {
			roles, err := a.Access.ListRoles(ctx)
			if err != nil {
				return nil, err
			}
			out := make([]adminsearch.Role, 0, len(roles))
			for _, r := range roles {
				out = append(out, adminsearch.Role{ID: r.ID, Name: r.Name})
			}
			return out, nil
		},
		Jobs: func() []adminsearch.Job {
			jobs := a.Jobs.List()
			out := make([]adminsearch.Job, 0, len(jobs))
			for _, j := range jobs {
				out = append(out, adminsearch.Job{ID: j.ID, Kind: j.Kind, Key: j.Key, State: string(j.State), CreatedAt: j.CreatedAt})
			}
			return out
		},
		LibraryName: func(ctx context.Context, id string) string {
			lib, err := a.Store.GetLibrary(ctx, id)
			if err != nil {
				return ""
			}
			return lib.Name
		},
	}
}
