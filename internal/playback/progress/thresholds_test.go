package progress

import "testing"

func TestThresholdsDefaultsMatchBuiltIn(t *testing.T) {
	// Nil thresholds keep the behaviour from before they existed: any saved
	// position resumes, and 90% marks the item watched.
	var nilThresholds *Thresholds
	th := thresholdsOrDefault(nilThresholds)
	if !th.resumable(1, 1000) {
		t.Error("a position of 1 ms should resume by default")
	}
	if th.watched(899, 1000) || !th.watched(900, 1000) {
		t.Error("watched should start at 90% by default")
	}
}

func TestThresholdsResumeAndWatched(t *testing.T) {
	th := NewThresholds(10, 95)
	tests := []struct {
		name     string
		position int64
		duration int64
		resume   bool
		watched  bool
	}{
		{name: "below minimum", position: 99, duration: 1000, resume: false, watched: false},
		{name: "at minimum", position: 100, duration: 1000, resume: true, watched: false},
		{name: "below watched", position: 949, duration: 1000, resume: true, watched: false},
		{name: "at watched", position: 950, duration: 1000, resume: true, watched: true},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			if got := th.resumable(tc.position, tc.duration); got != tc.resume {
				t.Errorf("resumable = %v, want %v", got, tc.resume)
			}
			if got := th.watched(tc.position, tc.duration); got != tc.watched {
				t.Errorf("watched = %v, want %v", got, tc.watched)
			}
		})
	}
}

func TestThresholdsSetApplies(t *testing.T) {
	th := NewThresholds(0, 90)
	th.SetMin(50)
	th.SetMax(100)
	if th.resumable(400, 1000) || !th.resumable(500, 1000) {
		t.Error("SetMin should move the resume minimum")
	}
	if th.watched(999, 1000) || !th.watched(1000, 1000) {
		t.Error("SetMax should move the watched threshold")
	}
}
