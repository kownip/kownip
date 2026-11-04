package browse

import (
	"errors"
	"net/http"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
)

// rowTemplate is a row moss offers: a title and the sort its titles are in. A
// row is fetched alone or with the title filters applied on top, so a shortcut
// such as Anime plus Just added is a filter on a row, not a stored collection.
type rowTemplate struct {
	ID    string
	Title string
	Sort  catalog.TitleSort
}

// rowTemplates are the rows moss offers, in the order a client shows them.
var rowTemplates = []rowTemplate{
	{ID: "just_added", Title: "Just added", Sort: catalog.SortAddedDesc},
	{ID: "top_rated", Title: "Top rated", Sort: catalog.SortRatingDesc},
}

func findRowTemplate(id string) (rowTemplate, bool) {
	for _, t := range rowTemplates {
		if t.ID == id {
			return t, true
		}
	}
	return rowTemplate{}, false
}

type rowJSON struct {
	ID    string `json:"id"`
	Title string `json:"title"`
	Sort  string `json:"sort"`
}

type rowListResponse struct {
	Items []rowJSON `json:"items"`
}

// listRows lists the rows moss offers. They are the same for every user; what a
// user sees in each is decided when the row is fetched.
func (h *Handler) listRows(w http.ResponseWriter, r *http.Request) error {
	items := make([]rowJSON, 0, len(rowTemplates))
	for _, t := range rowTemplates {
		items = append(items, rowJSON{ID: t.ID, Title: t.Title, Sort: string(t.Sort)})
	}
	api.WriteJSON(w, http.StatusOK, rowListResponse{Items: items})
	return nil
}

// getRow pages through one row: its titles in its own sort, narrowed by the
// title filters, limited to the libraries the user may see.
func (h *Handler) getRow(w http.ResponseWriter, r *http.Request) error {
	tpl, ok := findRowTemplate(r.PathValue("id"))
	if !ok {
		return api.NotFound("row not found")
	}
	// The sort belongs to the row, so a request may name it only to agree.
	if s := r.URL.Query().Get("sort"); s != "" && s != string(tpl.Sort) {
		return api.BadRequest("invalid_sort", "row %s is sorted by %s", tpl.ID, tpl.Sort)
	}
	lq, err := parseListQuery(r.URL.RawQuery, tpl.Sort)
	if err != nil {
		return err
	}
	filter, err := parseTitleFilter(lq.query)
	if err != nil {
		return err
	}
	scope, err := h.titleScope(r.Context())
	if err != nil {
		return err
	}
	if done, err := h.revalidate(w, r, scope); done || err != nil {
		return err
	}
	page, err := h.titlePage(r.Context(), catalog.TitleQuery{
		Scope:  scope,
		Filter: filter,
		Sort:   tpl.Sort,
		After:  lq.after,
	}, lq.limit)
	if errors.Is(err, catalog.ErrBadCursor) {
		return api.BadRequest("invalid_cursor", "cursor is malformed")
	}
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusOK, titleListResponse{Items: titleItems(page.rows), HasMore: page.hasMore, NextCursor: page.next})
	return nil
}
