package metadata

import (
	"context"
	"errors"
	"fmt"
	"sort"

	"github.com/kownip/moss/internal/catalog"
)

// RefreshSeries looks the series up at every configured series provider and,
// if any match, applies the merged series metadata and then the episodes of
// each stored season. An unmatched or manual series is left untouched. A
// provider error other than ErrNotConfigured aborts the refresh before anything
// is written, so a flaky network never turns into a false "unmatched".
//
// Seasons and episodes are filled in from the highest-priority provider that
// matched, because a season's episodes belong to one provider's numbering.
func (s *Service) RefreshSeries(ctx context.Context, seriesID string) (Outcome, error) {
	// Rejected up front: the id becomes a directory name under DataDir.
	if !safeID(seriesID) {
		return "", fmt.Errorf("metadata: invalid series id %q", seriesID)
	}
	series, err := s.store.GetSeries(ctx, seriesID)
	if err != nil {
		return "", fmt.Errorf("metadata: get series: %w", err)
	}
	if series.MatchStatus == catalog.MatchManual {
		return OutcomeSkipped, nil
	}
	stored, err := s.store.ExternalIDs(ctx, catalog.OwnerSeries, seriesID)
	if err != nil {
		return "", fmt.Errorf("metadata: external ids: %w", err)
	}

	type match struct {
		provider SeriesProvider
		info     *SeriesInfo
	}
	var infos []*SeriesInfo
	var matches []match
	used := 0
	for _, p := range s.providers {
		sp, ok := p.(SeriesProvider)
		if !ok {
			continue
		}
		info, configured, err := s.lookupSeries(ctx, p, sp, series, stored[p.Name()])
		if err != nil {
			return "", fmt.Errorf("metadata: %s: %w", p.Name(), err)
		}
		if !configured {
			continue
		}
		used++
		if info != nil {
			infos = append(infos, info)
			matches = append(matches, match{sp, info})
		}
	}
	if used == 0 {
		return OutcomeSkipped, nil
	}
	if len(infos) == 0 {
		return OutcomeUnmatched, nil
	}

	merged := mergeSeriesInfos(infos)
	u, err := buildSeriesUpdate(series, merged)
	if err != nil {
		return "", fmt.Errorf("metadata: build update: %w", err)
	}
	if err := s.store.ApplySeriesMetadata(ctx, seriesID, u); err != nil {
		return "", fmt.Errorf("metadata: apply: %w", err)
	}

	others := make([]string, 0, len(merged.OtherIDs))
	for k := range merged.OtherIDs {
		others = append(others, k)
	}
	sort.Strings(others)
	for _, k := range others {
		if err := s.store.SetExternalID(ctx, catalog.OwnerSeries, seriesID, k, merged.OtherIDs[k]); err != nil {
			return OutcomeMatched, fmt.Errorf("metadata: set external id %s: %w", k, err)
		}
	}
	// Provider ids last so they win over an OtherIDs entry of the same name.
	for _, in := range infos {
		if in.Credits != nil {
			if err := s.store.ReplaceCredits(ctx, catalog.OwnerSeries, seriesID, in.Provider, *in.Credits); err != nil {
				return OutcomeMatched, fmt.Errorf("metadata: replace series credits: %w", err)
			}
		}
		if err := s.store.SetExternalID(ctx, catalog.OwnerSeries, seriesID, in.Provider, in.ExternalID); err != nil {
			return OutcomeMatched, fmt.Errorf("metadata: set external id %s: %w", in.Provider, err)
		}
		if len(in.Raw) > 0 {
			if err := s.store.SaveSeriesProviderData(ctx, seriesID, in.Provider, s.now(), in.Raw); err != nil {
				return OutcomeMatched, fmt.Errorf("metadata: save provider data %s: %w", in.Provider, err)
			}
		}
	}

	seriesMeta, err := s.linkTitle(ctx, catalog.OwnerSeries, seriesID, seriesTitle(matches[0].info))
	if err != nil {
		return OutcomeMatched, err
	}
	if err := s.refreshSeasons(ctx, seriesID, seriesMeta, matches[0].provider, matches[0].info); err != nil {
		return OutcomeMatched, err
	}
	if err := s.refreshImagesFor(ctx, catalog.OwnerSeries, seriesID, []imageKinds{
		{catalog.ImagePoster, merged.Posters},
		{catalog.ImageBackdrop, merged.Backdrops},
		{catalog.ImageLogo, merged.Logos},
	}); err != nil {
		return OutcomeMatched, err
	}
	// Downloads fail quietly on cancel; surface it so callers stop.
	return OutcomeMatched, ctx.Err()
}

// lookupSeries finds the series at one provider. configured is false when the
// provider answered ErrNotConfigured; info is nil when nothing matched.
func (s *Service) lookupSeries(ctx context.Context, p Provider, sp SeriesProvider, series catalog.Series, storedID string) (info *SeriesInfo, configured bool, err error) {
	q := Query{Title: series.Title, Year: series.Year}
	if storedID != "" {
		in, err := sp.Series(ctx, storedID)
		switch {
		case err == nil:
			return s.completeSeries(in, p, storedID), true, nil
		case errors.Is(err, ErrNotConfigured):
			return nil, false, nil
		case !errors.Is(err, ErrNotFound):
			return nil, true, err
		}
		s.log.Info("stored external id not found, searching", "provider", p.Name(), "series", series.ID)
	}
	cands, err := sp.SearchSeries(ctx, q)
	if errors.Is(err, ErrNotConfigured) {
		return nil, false, nil
	}
	if err != nil {
		return nil, true, err
	}
	c, ok := chooseCandidate(q, cands)
	if !ok {
		return nil, true, nil
	}
	in, err := sp.Series(ctx, c.ExternalID)
	switch {
	case errors.Is(err, ErrNotConfigured):
		return nil, false, nil
	case errors.Is(err, ErrNotFound):
		return nil, true, nil
	case err != nil:
		return nil, true, err
	}
	return s.completeSeries(in, p, c.ExternalID), true, nil
}

// completeSeries makes sure the info names its provider and id, as they are
// stored.
func (s *Service) completeSeries(in *SeriesInfo, p Provider, id string) *SeriesInfo {
	if in == nil {
		return nil
	}
	c := *in
	c.Provider = p.Name()
	if c.ExternalID == "" {
		c.ExternalID = id
	}
	return &c
}

// refreshSeasons applies each stored season's provider details, matching
// episodes by season and episode number. Episodes the provider does not know
// are left untouched; a season the provider does not know is skipped.
func (s *Service) refreshSeasons(ctx context.Context, seriesID, seriesMeta string, sp SeriesProvider, info *SeriesInfo) error {
	seasons, err := s.store.ListSeasons(ctx, seriesID)
	if err != nil {
		return fmt.Errorf("metadata: list seasons: %w", err)
	}
	for _, season := range seasons {
		if err := ctx.Err(); err != nil {
			return err
		}
		si, err := sp.Season(ctx, info.ExternalID, season.Number)
		switch {
		case errors.Is(err, ErrNotFound):
			s.log.Info("season not found at provider", "series", seriesID, "season", season.Number)
			continue
		case err != nil:
			return fmt.Errorf("metadata: %s: season %d: %w", info.Provider, season.Number, err)
		}
		if si.Credits != nil {
			if err := s.store.ReplaceCredits(ctx, catalog.OwnerSeason, season.ID, info.Provider, *si.Credits); err != nil {
				return fmt.Errorf("metadata: replace season credits: %w", err)
			}
		}
		episodes, err := s.store.ListEpisodes(ctx, season.ID)
		if err != nil {
			return fmt.Errorf("metadata: list episodes: %w", err)
		}
		if err := s.applySeason(ctx, season, si, episodes, titleParent{seriesMeta, info.Provider, info.ExternalID}); err != nil {
			return err
		}
		if cp, ok := sp.(EpisodeCreditsProvider); ok {
			available := make(map[int]bool, len(si.Episodes))
			for _, ep := range si.Episodes {
				available[ep.Number] = true
			}
			for _, ep := range episodes {
				if !available[ep.Number] {
					continue
				}
				credits, err := cp.EpisodeCredits(ctx, info.ExternalID, season.Number, ep.Number)
				if err != nil {
					return fmt.Errorf("metadata: episode %d credits: %w", ep.Number, err)
				}
				if err := s.store.ReplaceCredits(ctx, catalog.OwnerEpisode, ep.ID, info.Provider, credits); err != nil {
					return fmt.Errorf("metadata: replace episode credits: %w", err)
				}
			}
		}
	}
	return nil
}

// titleParent names the series' titles_metadata row, under which season and
// episode rows are stored; id is "" when the store keeps no title metadata.
type titleParent struct{ id, provider, externalID string }

// applySeason applies one provider season to a stored season and its episodes.
func (s *Service) applySeason(ctx context.Context, season catalog.Season, si *SeasonInfo, episodes []catalog.Episode, parent titleParent) error {
	if parent.id != "" {
		title := si.Title
		if title == "" {
			title = fmt.Sprintf("Season %d", season.Number)
		}
		if _, err := s.linkTitle(ctx, catalog.OwnerSeason, season.ID, catalog.TitleMetadata{
			Kind: catalog.TitleSeason, Provider: parent.provider, ProviderID: seasonProviderID(parent.externalID, season.Number),
			ParentID: parent.id, Title: title, Overview: si.Overview, Date: si.AirDate, Year: yearOfDate(si.AirDate),
			SeasonNumber: season.Number, PosterURL: firstURL(si.Posters),
		}); err != nil {
			return err
		}
	}
	if err := s.refreshImagesFor(ctx, catalog.OwnerSeason, season.ID, []imageKinds{
		{catalog.ImagePoster, si.Posters},
	}); err != nil {
		return err
	}
	byNumber := make(map[int]EpisodeInfo, len(si.Episodes))
	for _, e := range si.Episodes {
		if _, dup := byNumber[e.Number]; !dup {
			byNumber[e.Number] = e
		}
	}
	for _, ep := range episodes {
		pe, ok := byNumber[ep.Number]
		if !ok {
			continue
		}
		u := buildEpisodeUpdate(ep, pe)
		if err := s.store.ApplyEpisodeMetadata(ctx, ep.ID, u); err != nil {
			return fmt.Errorf("metadata: apply episode %d: %w", ep.Number, err)
		}
		if parent.id != "" && pe.Title != "" {
			if _, err := s.linkTitle(ctx, catalog.OwnerEpisode, ep.ID, catalog.TitleMetadata{
				Kind: catalog.TitleEpisode, Provider: parent.provider,
				ProviderID: episodeProviderID(parent.externalID, season.Number, pe.Number), ParentID: parent.id,
				Title: pe.Title, Overview: pe.Overview, Date: pe.AirDate, Year: yearOfDate(pe.AirDate),
				RuntimeS: pe.RuntimeS, SeasonNumber: season.Number, EpisodeNumber: pe.Number, PosterURL: firstURL(pe.Stills),
			}); err != nil {
				return err
			}
		}
		if err := s.refreshImagesFor(ctx, catalog.OwnerEpisode, ep.ID, []imageKinds{
			{catalog.ImageThumb, pe.Stills},
		}); err != nil {
			return err
		}
	}
	return nil
}

// RefreshSeriesLibrary refreshes every series of a shows library one after
// another. It reports {0,total} first and then one update per series, keeps
// going after a per-series failure (recorded in Result), and returns ctx.Err()
// when cancelled.
func (s *Service) RefreshSeriesLibrary(ctx context.Context, libraryID string, report func(Progress)) (Result, error) {
	var res Result
	if report == nil {
		report = func(Progress) {}
	}
	series, err := s.store.ListSeries(ctx, libraryID)
	if err != nil {
		return res, fmt.Errorf("metadata: list series: %w", err)
	}
	total := len(series)
	report(Progress{0, total})
	for i, ser := range series {
		if err := ctx.Err(); err != nil {
			return res, err
		}
		out, err := s.RefreshSeries(ctx, ser.ID)
		switch {
		case err != nil && ctx.Err() != nil:
			if out == OutcomeMatched {
				res.Matched++
			}
			return res, ctx.Err()
		case err != nil:
			res.Failed++
			res.addError(fmt.Sprintf("%s (%s): %v", ser.Title, ser.ID, err))
		case out == OutcomeMatched:
			res.Matched++
		case out == OutcomeUnmatched:
			res.Unmatched++
		default:
			res.Skipped++
		}
		report(Progress{i + 1, total})
	}
	s.log.Info("metadata: finished",
		"matched", res.Matched, "unmatched", res.Unmatched,
		"skipped", res.Skipped, "failed", res.Failed)
	return res, nil
}
