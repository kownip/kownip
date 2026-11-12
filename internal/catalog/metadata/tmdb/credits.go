package tmdb

import (
	"context"
	"encoding/json"
	"fmt"
	"net/url"
	"strconv"

	"github.com/kownip/moss/internal/catalog"
)

type creditPerson struct {
	ID                 int     `json:"id"`
	CreditID           string  `json:"credit_id"`
	Name               string  `json:"name"`
	OriginalName       string  `json:"original_name"`
	Gender             int     `json:"gender"`
	KnownForDepartment string  `json:"known_for_department"`
	Popularity         float64 `json:"popularity"`
	ProfilePath        string  `json:"profile_path"`
	Character          string  `json:"character"`
	Department         string  `json:"department"`
	Job                string  `json:"job"`
	Order              *int    `json:"order"`
	Roles              []struct {
		CreditID     string `json:"credit_id"`
		Character    string `json:"character"`
		EpisodeCount int    `json:"episode_count"`
	} `json:"roles"`
	Jobs []struct {
		CreditID     string `json:"credit_id"`
		Job          string `json:"job"`
		EpisodeCount int    `json:"episode_count"`
	} `json:"jobs"`
}

type creditResponse struct {
	Cast       []creditPerson `json:"cast"`
	GuestStars []creditPerson `json:"guest_stars"`
	Crew       []creditPerson `json:"crew"`
}

func (r *creditResponse) credits() *[]catalog.Credit {
	if r == nil || r.Cast == nil || r.Crew == nil {
		return nil
	}
	out := []catalog.Credit{}
	for _, group := range []struct {
		kind   string
		people []creditPerson
	}{{"cast", r.Cast}, {"cast", r.GuestStars}, {"crew", r.Crew}} {
		for _, p := range group.people {
			if p.ID <= 0 {
				continue
			}
			base := catalog.Credit{Provider: "tmdb", ProviderID: strconv.Itoa(p.ID), CreditID: p.CreditID, Name: p.Name, OriginalName: p.OriginalName, Gender: p.Gender, KnownForDepartment: p.KnownForDepartment, Popularity: p.Popularity, ProfilePath: p.ProfilePath, Kind: group.kind, Character: p.Character, Department: p.Department, Job: p.Job, Order: p.Order}
			if len(p.Roles) > 0 {
				for _, role := range p.Roles {
					c := base
					c.CreditID, c.Character, c.EpisodeCount = role.CreditID, role.Character, role.EpisodeCount
					out = append(out, c)
				}
				continue
			}
			if len(p.Jobs) > 0 {
				for _, job := range p.Jobs {
					c := base
					c.CreditID, c.Job, c.EpisodeCount = job.CreditID, job.Job, job.EpisodeCount
					out = append(out, c)
				}
				continue
			}
			out = append(out, base)
		}
	}
	return &out
}

func (c *Client) EpisodeCredits(ctx context.Context, seriesID string, season, episode int) ([]catalog.Credit, error) {
	if id, err := strconv.ParseUint(seriesID, 10, 63); err != nil || id == 0 || season < 0 || episode < 0 {
		return nil, fmt.Errorf("tmdb: invalid episode coordinates")
	}
	path := "/tv/" + seriesID + "/season/" + strconv.Itoa(season) + "/episode/" + strconv.Itoa(episode) + "/credits"
	body, err := c.get(ctx, path, url.Values{"language": {c.language}})
	if err != nil {
		return nil, err
	}
	var response creditResponse
	if err := json.Unmarshal(body, &response); err != nil {
		return nil, fmt.Errorf("tmdb: decode episode credits: %w", err)
	}
	credits := response.credits()
	if credits == nil {
		return nil, fmt.Errorf("tmdb: incomplete episode credits response")
	}
	return *credits, nil
}
