<template>
  <div class="container">
    <PageTitle />

    <!-- Prompt to provide emergency contact info -->
    <div v-if="userRecord && (!userRecord.emergency_name || !userRecord.emergency_phone)" class="alert alert-warning" role="alert">
      <i class="bi bi-exclamation-triangle-fill"></i>&nbsp;Please <RouterLink to="/profile.html" class="alert-link">provide an emergency contact</RouterLink>.
    </div>

    <!-- Open polls -->
    <div v-for="entry in unvotedPolls" :key="entry.poll.id" class="alert alert-info" role="alert">
      <i class="bi bi-info-circle"></i>&nbsp;There is an open poll: <RouterLink :to="{ path: '/polls.html', hash: '#poll-' + entry.poll.id }" class="alert-link">{{ entry.poll.question }}</RouterLink>
    </div>

    <!-- Unread blog posts, newest first. A single post sits on the heading's
         line; several are listed beneath it. -->
    <div v-if="unreadPosts.length > 0" class="alert alert-info unread-posts" role="alert">
      <template v-if="!singleUnreadPost"><i class="bi bi-newspaper"></i>&nbsp;There are new blog posts:</template>
      <ul class="list-unstyled mb-0" :class="{ 'mt-2': !singleUnreadPost }">
        <li v-for="post in shownUnreadPosts" :key="post.id" class="d-flex align-items-center gap-2" :class="{ 'mt-1': !singleUnreadPost }">
          <span class="me-auto">
            <template v-if="singleUnreadPost"><i class="bi bi-newspaper"></i>&nbsp;There is a new blog post: </template>
            <RouterLink :to="{ name: 'blog_post', params: { location: postLocation(post.title) } }" class="alert-link">{{ post.title }}</RouterLink>
          </span>
          <button type="button" class="btn btn-outline-primary btn-sm text-nowrap" :disabled="markingRead.has(post.id)" @click="markRead(post)">
            <i class="bi bi-check2"></i> Mark as Read
          </button>
        </li>
      </ul>
      <div v-if="hiddenUnreadCount > 0" class="mt-2">
        &hellip;and <RouterLink :to="{ name: 'blog' }" class="alert-link">{{ hiddenUnreadCount }} more</RouterLink>.
      </div>
    </div>

    <div v-if="!user" class="alert alert-light" role="alert">
      You are not logged in.
      <RouterLink :to="loginRoute(route.fullPath)" role="button" class="btn btn-success rounded-pill mx-2">Login to Book</RouterLink>
    </div>

    <!-- Weekly pagination, or daily for the calendar on a narrow screen -->
    <PagerBar
      :indices="pager.indices.value"
      :offset="pager.offset.value"
      :home="pager.home.value"
      :label="periodLabel"
      @select="selectPeriod"
      @back="pager.back()"
      @forward="pager.forward()"
      @reset="pager.reset()"
    >
      <button v-if="viewMode === 'list'" type="button" class="btn btn-outline-primary ms-1" title="Switch to Calendar View" @click="viewMode = 'cal'"><i class="bi bi-calendar3"></i></button>
      <button v-else type="button" class="btn btn-outline-primary ms-1" title="Switch to List View" @click="viewMode = 'list'"><i class="bi bi-list-ul"></i></button>
    </PagerBar>

    <!-- The period's sessions slide in from the side they were paged from
         once loaded (see .slide-* in styles/al.css); a swipe pages too -->
    <div ref="slideFrame" class="slide-frame">
    <Transition :name="slideDirection ? 'slide-' + slideDirection : 'none'">
    <!-- List view -->
    <table v-if="viewMode === 'list'" :key="'list/' + shownPeriod?.key" class="table table-borderless table-sm align-middle">
      <thead>
        <tr>
          <th scope="col">When</th>
          <th scope="col">Trainer</th>
          <th scope="col">What &amp; Where</th>
          <th v-if="user" scope="col"><span class="visually-hidden">Actions</span></th>
        </tr>
      </thead>
      <tbody v-for="session in sessions" :key="session.id">
        <tr class="border-top" :class="{ 'session-past': isPast(session.datetime), 'session-booked': isBookedUpcoming(session), 'border-bottom': !session.notes }">
          <td :rowspan="session.notes ? 2 : 1">
            <!-- Yesterday/Today/Tomorrow where they apply; otherwise the full
                 date on wide screens, abbreviated below the md breakpoint.
                 Links to the session's own page. -->
            <RouterLink :to="sessionRoute(session)" :class="{ 'link-secondary': isPast(session.datetime) }">
              <template v-if="displayRelativeDay(session.datetime, now)">{{ displayRelativeDay(session.datetime, now) }}</template>
              <template v-else>
                <span class="d-none d-md-inline">{{ displayFullDate(session.datetime) }}</span>
                <span class="d-md-none">{{ displayVenueDate(session.datetime) }}</span>
              </template>
              {{ displayVenueTime(session.datetime) }}
            </RouterLink>
          </td>
          <td :rowspan="session.notes ? 2 : 1">
            <div v-if="session.trainer">
              <TrainerName :icon="false" :trainer="session.trainer" :muted="isPast(session.datetime)" />
            </div>
            <div v-else>N/A</div>
          </td>
          <td>
            <span>{{ session.session_type.name }}</span>
            <span v-if="session.location">,
              <LocationName :location="session.location" :muted="isPast(session.datetime)" />
            </span>
            <WeatherIndicator :period="forecasts.periodFor(session)" class="ms-1" />
            <BookingCountPill :session="session" class="ms-1" />
            <FreeSessionPill :session="session" class="ms-1" />
            <SessionRatings :session="session" />
          </td>
          <td v-if="user" class="session-actions px-2">
            <SessionControls :session="session" :now="now" menu-end v-bind="dialogs?.handlers" />
          </td>
        </tr>
        <tr v-if="session.notes" class="border-bottom" :class="{ 'session-past': isPast(session.datetime), 'session-booked': isBookedUpcoming(session) }">
          <td colspan="4" v-html="sanitizeHtml(session.notes)"></td>
        </tr>
      </tbody>
    </table>

    <!-- Calendar view: a column per day of the week, or a single day on a
         narrow screen where the pager already names the day -->
    <table v-else :key="'cal/' + shownPeriod?.key" class="table table-sm table-borderless">
      <thead>
        <tr class="border-top">
          <th v-for="day in days" :key="day.index" scope="col" class="border-end bg-light-subtle" :class="{ 'bg-opacity-50': !day.isToday, 'border-start': day.index === 0 }">
            <template v-if="shownDays === 1">{{ displayLongDate(day.date) }}</template>
            <template v-else>
              <span class="d-lg-none">{{ displayCalendarDate(day.date, 's') }}</span>
              <span class="d-none d-lg-block">{{ displayCalendarDate(day.date, 'l') }}</span>
            </template>
          </th>
        </tr>
      </thead>
      <tbody>
        <tr v-for="hour in sessionsByHour" :key="hour.time">
          <td v-for="day in hour.days" :key="day.index" class="border-start border-end" :class="{ 'bg-light-subtle': day.isToday }">
            <div
              v-for="session in day.sessions"
              :key="session.id"
              class="border rounded p-1 hover-expand"
              :class="isPast(session.datetime) ? 'bg-secondary-subtle text-secondary' : isBookedUpcoming(session) ? 'session-booked' : 'border-primary bg-primary-subtle'"
            >
              <div class="d-flex align-items-center mb-1">
                <strong><RouterLink :to="sessionRoute(session)" :class="{ 'link-secondary': isPast(session.datetime) }">{{ displayVenueTime(session.datetime) }}</RouterLink> {{ session.session_type.name }}</strong>
                <BookingCountPill :session="session" class="ms-auto" />
                <FreeSessionPill :session="session" class="ms-1" />
              </div>
              <div v-if="session.location" class="d-flex align-items-center">
                <LocationName :location="session.location" :muted="isPast(session.datetime)" icon full />
                <WeatherIndicator :period="forecasts.periodFor(session)" class="ms-auto ps-1" />
              </div>
              <div v-if="session.trainer">
                <TrainerName :trainer="session.trainer" :muted="isPast(session.datetime)" full />
              </div>
              <SessionRatings :session="session" />
              <div v-if="session.notes" class="text-wrap" style="max-width: 15rem;" v-html="sanitizeHtml(session.notes)"></div>
              <SessionControls :session="session" :now="now" v-bind="dialogs?.handlers" />
            </div>
          </td>
        </tr>
        <tr class="border-bottom"></tr>
      </tbody>
    </table>
    </Transition>

    <!-- The previous period stays in place until the new one arrives; a
         spinner over it shows the wait when that takes a moment -->
    <div v-if="loading" class="loading-overlay" role="status">
      <div class="spinner-border text-primary"><span class="visually-hidden">Loading…</span></div>
    </div>
    </div>

    <p class="text-center text-secondary">
      <template v-if="shownDays === 1">Showing {{ displayFullDate(shownStart) }}. Found {{ sessions.length }} session(s) for selected day.</template>
      <template v-else>Showing week commencing {{ displayFullDate(shownStart) }}. Found {{ sessions.length }} session(s) for selected week.</template>
      Session times shown are local to the venue.
      <template v-if="forecasts.anyShown.value">
        Weather forecasts from <a :href="WEATHER_CREDIT.url" class="link-secondary">{{ WEATHER_CREDIT.name }}</a>
        (<a :href="WEATHER_CREDIT.licenceUrl" class="link-secondary">{{ WEATHER_CREDIT.licenceName }}</a>).
      </template>
    </p>

    <!-- Booking, waitlist, feedback and delete dialogs -->
    <SessionActionDialogs ref="dialogs" @changed="loadSessions" @deleted="loadSessions" />
  </div>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, reactive, ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import {
  addDays, displayDate, displayDateRange, displayFullDate, displayLongDate, displayRelativeDay, displayVenueDate, displayVenueTime,
  getUserRecord, isPast, isSameDay, listPolls, listPosts, listSessions, markPostRead, postLocation, startOfDay, startOfWeek, WEATHER_CREDIT,
  type PollWithVotes, type PostSummary, type Session, type UserRecord
} from '@pfnext/shared'
import BookingCountPill from '@/components/BookingCountPill.vue'
import FreeSessionPill from '@/components/FreeSessionPill.vue'
import LocationName from '@/components/LocationName.vue'
import PagerBar from '@/components/PagerBar.vue'
import PageTitle from '@/components/PageTitle.vue'
import SessionActionDialogs from '@/components/SessionActionDialogs.vue'
import SessionControls from '@/components/SessionControls.vue'
import SessionRatings from '@/components/SessionRatings.vue'
import TrainerName from '@/components/TrainerName.vue'
import WeatherIndicator from '@/components/WeatherIndicator.vue'
import { useForecasts } from '@/composables/useForecasts'
import { useMediaQuery } from '@/composables/useMediaQuery'
import { useNow } from '@/composables/useNow'
import { usePagedWindow } from '@/composables/usePagedWindow'
import { useQueryState } from '@/composables/useQueryState'
import { useSwipe } from '@/composables/useSwipe'
import { loginRoute, sessionRoute } from '@/router'
import { user } from '@/stores/auth'
import { tryApi } from '@/stores/apiError'
import { sanitizeHtml } from '@/app/sanitize'

const MILLIS_IN_DAY = 24 * 60 * 60 * 1000
const MILLIS_IN_WEEK = 7 * MILLIS_IN_DAY
// Below Bootstrap's md breakpoint seven columns of session cards do not fit,
// so the calendar shows one day at a time
const NARROW_SCREEN_QUERY = '(max-width: 767.98px)'
const VIEW_MODE_STORAGE_KEY = 'view_mode'
const HOURS = Array.from({ length: 24 }, (_, hour) => String(hour).padStart(2, '0') + ':00')

type ViewMode = 'list' | 'cal'
type SlideDirection = 'forward' | 'back'

// Upcoming sessions the member has booked are highlighted in brass (see
// .session-booked in styles/al.css); past ones fall back to the muted style
function isBookedUpcoming(session: Session): boolean {
  return Boolean(session.booked) && !isPast(session.datetime)
}

const route = useRoute()
const now = useNow()
const query = useQueryState()
const narrowScreen = useMediaQuery(NARROW_SCREEN_QUERY)

const sessions = ref<Session[]>([])
// Asked for once the sessions arrive, never holding them up
const forecasts = useForecasts(sessions)
const userRecord = ref<UserRecord | null>(null)
const polls = ref<PollWithVotes[]>([])
const posts = ref<PostSummary[]>([])
// Posts whose Mark as Read request is in flight
const markingRead = reactive(new Set<number>())
const viewMode = ref<ViewMode>(readViewMode())

// The period shown is a week, or a single day for the calendar on a narrow
// screen. Each has its own pager whose home block starts at offset 0, this
// week or today; earlier periods are a step back.
const daily = computed(() => viewMode.value === 'cal' && narrowScreen.value)
const weekPager = usePagedWindow(4, 0)
const dayPager = usePagedWindow(3, 0)
const pager = computed(() => (daily.value ? dayPager : weekPager))

const dialogs = ref<InstanceType<typeof SessionActionDialogs> | null>(null)

const today = startOfDay(new Date())
const currentWeekStart = startOfWeek(today)
const periodDays = computed(() => (daily.value ? 1 : 7))
const periodStart = computed(() => addDays(daily.value ? today : currentWeekStart, periodDays.value * pager.value.offset.value))
const periodKey = computed(() => periodStart.value.getTime() + '/' + periodDays.value)

// The period on display lags the selected one: the sessions table is keyed
// by the period its rows belong to, so it is swapped (with a slide) only
// once the new period has loaded, and until then the calendar's days and
// the footer are still the old period's, under a spinner. The slide's
// direction is that of the paging that asked for it.
const shownPeriod = ref<{ key: string; start: Date; days: number } | null>(null)
const shownStart = computed(() => shownPeriod.value?.start ?? periodStart.value)
const shownDays = computed(() => shownPeriod.value?.days ?? periodDays.value)
const loading = ref(false)
const slideDirection = ref<SlideDirection | null>(null)
const slideFrame = ref<HTMLElement | null>(null)
useSwipe(slideFrame, { onSwipeLeft: () => page(1), onSwipeRight: () => page(-1) })

const unvotedPolls = computed(() => polls.value.filter((entry) => entry.poll.open && entry.votes.length === 0))

// Published posts the user has not read, leaving out those from before they
// joined. Nothing is listed until their record (with its creation time) loads.
const unreadPosts = computed(() => {
  if (!userRecord.value) {
    return []
  }
  const joined = new Date(userRecord.value.created_at)
  return posts.value.filter((post) => post.read_at === null && post.published_at !== null && new Date(post.published_at) >= joined)
})

// Members who have never read the blog may still have a backlog, so only
// the newest few are listed
const MAX_UNREAD_POSTS_SHOWN = 3
const singleUnreadPost = computed(() => unreadPosts.value.length === 1)
const shownUnreadPosts = computed(() => unreadPosts.value.slice(0, MAX_UNREAD_POSTS_SHOWN))
const hiddenUnreadCount = computed(() => unreadPosts.value.length - shownUnreadPosts.value.length)

interface CalendarDay {
  index: number
  date: Date
  isToday: boolean
  sessions: Session[]
}

const days = computed<CalendarDay[]>(() =>
  Array.from({ length: shownDays.value }, (_, index) => {
    const date = addDays(shownStart.value, index)
    return { index, date, isToday: isSameDay(date, today), sessions: [] }
  })
)

// Calendar grid: one row per hour, one cell per day
const sessionsByHour = computed(() => {
  const rows = HOURS.map((time) => ({
    time,
    days: days.value.map((day) => ({ ...day, sessions: [] as Session[] }))
  }))
  for (const session of sessions.value) {
    const datetime = new Date(session.datetime)
    const hour = displayVenueTime(datetime).split(':')[0]
    const row = rows.find((r) => r.time === hour + ':00')
    const dayIndex = days.value.findIndex((day) => isSameDay(day.date, datetime))
    row?.days[dayIndex]?.sessions.push(session)
  }
  return rows
})

// Pager offsets of the day and of the week holding `date`. Rounded because
// a day or week spanning a clock change is an hour short or long.
function dayOffsetOf(date: Date): number {
  return Math.round((startOfDay(date).getTime() - today.getTime()) / MILLIS_IN_DAY)
}

function weekOffsetOf(date: Date): number {
  return Math.round((startOfWeek(date).getTime() - currentWeekStart.getTime()) / MILLIS_IN_WEEK)
}

// Moves the current pager to the period holding `date`. A whole week asked
// for in the daily view opens on its Monday, or on today for this week.
function showDate(date: Date, wholeWeek: boolean) {
  if (!daily.value) {
    weekPager.jumpTo(weekOffsetOf(date))
  } else if (!wholeWeek) {
    dayPager.jumpTo(dayOffsetOf(date))
  } else {
    dayPager.jumpTo(weekOffsetOf(date) === 0 ? 0 : dayOffsetOf(startOfWeek(date)))
  }
}

// A YYYY-MM-DD query value as a local calendar date
function parseDateParam(value: string | null): Date | null {
  const match = value && /^(\d{4})-(\d{2})-(\d{2})$/.exec(value)
  return match ? new Date(Number(match[1]), Number(match[2]) - 1, Number(match[3])) : null
}

function readViewMode(): ViewMode {
  try {
    return localStorage.getItem(VIEW_MODE_STORAGE_KEY) === 'list' ? 'list' : 'cal'
  } catch {
    return 'cal'
  }
}

function periodLabel(offset: number): string {
  if (daily.value) {
    if (offset === -1) return 'Yesterday'
    if (offset === 0) return 'Today'
    if (offset === 1) return 'Tomorrow'
    return displayDate(addDays(today, offset))
  }
  if (offset === -1) return 'Last Week'
  if (offset === 0) return 'This Week'
  if (offset === 1) return 'Next Week'
  const start = addDays(currentWeekStart, offset * 7)
  return displayDateRange(start, addDays(start, 6))
}

function displayCalendarDate(date: Date, length: 's' | 'l'): string {
  const options: Intl.DateTimeFormatOptions = length === 's' ? { weekday: 'short' } : { weekday: 'short', day: 'numeric', month: 'short' }
  return date.toLocaleDateString(undefined, options)
}

async function loadSessions() {
  const key = periodKey.value
  const start = periodStart.value
  const days = periodDays.value
  // A reload of the period already shown (after a waitlist change, say) is
  // not worth a spinner
  if (key !== shownPeriod.value?.key) {
    loading.value = true
  }
  const result = await tryApi(() => listSessions(start, addDays(start, days)))
  // A reply overtaken by further paging is dropped: its period is gone, and
  // the later request will clear the spinner
  if (key !== periodKey.value) {
    return
  }
  if (result) {
    sessions.value = result
    shownPeriod.value = { key, start, days }
  }
  loading.value = false
}

async function loadUser() {
  userRecord.value = user.value ? ((await tryApi(() => getUserRecord(user.value!.id))) ?? null) : null
}

async function loadPolls() {
  if (!user.value) {
    polls.value = []
    return
  }
  polls.value = (await tryApi(() => listPolls({ personId: user.value!.id }))) ?? []
}

// Published posts, newest first, with the logged-in user's read times
async function loadPosts() {
  if (!user.value) {
    posts.value = []
    return
  }
  posts.value = (await tryApi(() => listPosts())) ?? []
}

async function markRead(post: PostSummary) {
  markingRead.add(post.id)
  const done = await tryApi(async () => {
    await markPostRead(post.id)
    return true
  })
  markingRead.delete(post.id)
  if (done) {
    posts.value = posts.value.map((p) => (p.id === post.id ? { ...p, read_at: new Date().toISOString() } : p))
  }
}

function selectPeriod(offset: number) {
  pager.value.offset.value = offset
}

// One period on (or back), sliding the pager's block along if needed
function page(step: number) {
  pager.value.jumpTo(pager.value.offset.value + step)
}

// A bookmarked or emailed ?week= or ?day= opens on that period, whichever
// kind of period is being shown. Done before the period watcher is
// registered so the initial load below is the only one.
const dayParam = parseDateParam(query.get('day'))
const weekParam = parseDateParam(query.get('week'))
if (dayParam) {
  showDate(dayParam, false)
} else if (weekParam) {
  showDate(weekParam, true)
}

// Rotating the phone or switching view swaps the pager: carry the period
// over, so the selected week's Monday (or today) is shown as a day, and the
// selected day as part of its week
watch(daily, (isDaily) => {
  showDate(isDaily ? addDays(currentWeekStart, 7 * weekPager.offset.value) : addDays(today, dayPager.offset.value), isDaily)
})

// Keep the selected period in the URL so it can be bookmarked, and load it.
// Moving to a later period slides forward, to an earlier one back; a change
// of period length (week to day or back) is not a paging, so no slide.
watch([() => periodStart.value.getTime(), periodDays], ([start, length], [previousStart, previousLength]) => {
  slideDirection.value = length !== previousLength ? null : start > previousStart ? 'forward' : 'back'
  const date = pager.value.offset.value === 0 ? null : periodStart.value.toLocaleDateString('sv')
  query.update(daily.value ? { week: null, day: date } : { day: null, week: date })
  void loadSessions()
})

watch(viewMode, (mode) => {
  slideDirection.value = null
  try {
    localStorage.setItem(VIEW_MODE_STORAGE_KEY, mode)
  } catch {
    // Preference simply not remembered
  }
})

watch(user, () => {
  void loadUser()
  void loadPolls()
  void loadPosts()
})

void loadSessions()
void loadUser()
void loadPolls()
void loadPosts()

// Re-check polls and posts when the page is restored from the back/forward cache
const onPageReveal = () => {
  void loadPolls()
  void loadPosts()
}
window.addEventListener('pagereveal', onPageReveal)
onBeforeUnmount(() => window.removeEventListener('pagereveal', onPageReveal))
</script>
