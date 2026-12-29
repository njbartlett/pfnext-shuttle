<template>
  <div class="container">
    <template v-if="session">
      <PageTitle :title="session.session_type.name" />
      <p class="text-center fs-5 text-body-secondary">
        {{ displayFullDate(session.datetime) }}, {{ displayVenueTime(session.datetime) }}&ndash;{{ displayVenueTime(endTime) }}
      </p>

      <div class="d-flex align-items-center flex-wrap gap-2 my-3">
        <RouterLink :to="weekRoute" class="me-auto">&laquo; All Sessions {{ thisWeek ? 'This' : 'That' }} Week</RouterLink>
        <span v-if="shareStatus === 'failed'" class="text-danger small" role="status">Could not copy the link</span>
        <button type="button" class="btn btn-outline-primary btn-sm" title="Copy a link to this session" @click="share">
          <template v-if="shareStatus === 'copied'"><i class="bi bi-check2"></i>&nbsp;Link Copied</template>
          <template v-else><i class="bi bi-share"></i>&nbsp;Share</template>
        </button>
      </div>

      <div v-if="!user" class="alert alert-light" role="alert">
        You are not logged in.
        <RouterLink :to="loginRoute(route.fullPath)" role="button" class="btn btn-success rounded-pill mx-2">Login to Book</RouterLink>
      </div>

      <div class="card" :class="{ 'session-booked': booked, 'text-secondary': past }">
        <ul class="list-group list-group-flush">
          <li class="list-group-item bg-transparent">
            <i class="bi bi-clock"></i>&nbsp;{{ session.duration_mins }} minutes<template v-if="relativeDay">, {{ relativeDay.toLowerCase() }}</template>
            <span v-if="!past && !isPastAt(session.booking_deadline, now)" class="d-block form-text">
              Booking closes {{ displayFullDate(session.booking_deadline) }} at {{ displayVenueTime(session.booking_deadline) }}
            </span>
          </li>
          <li v-if="session.location" class="list-group-item bg-transparent d-flex align-items-center">
            <span>
              <LocationName :location="session.location" :muted="past" icon full map-link />
              <span v-if="session.location.address && session.location.address !== session.location.name" class="d-block form-text">{{ session.location.address }}</span>
            </span>
            <WeatherIndicator :period="forecasts.periodFor(session)" class="ms-auto ps-2" />
          </li>
          <li v-if="session.trainer" class="list-group-item bg-transparent">
            <TrainerName :trainer="session.trainer" :muted="past" full />
          </li>
          <li class="list-group-item bg-transparent">
            <BookingCountPill :session="session" />
            {{ bookingSummary }}
            <FreeSessionPill :session="session" class="ms-1" />
            <SessionRatings :session="session" />
          </li>
          <li v-if="session.notes" class="list-group-item bg-transparent" v-html="sanitizeHtml(session.notes)"></li>
          <li v-if="user" class="list-group-item bg-transparent">
            <SessionControls :session="session" :now="now" v-bind="dialogs?.handlers" />
          </li>
        </ul>
      </div>

      <p class="text-center text-secondary mt-3">
        Session times shown are local to the venue.
        <template v-if="forecasts.anyShown.value">
          Weather forecast from <a :href="WEATHER_CREDIT.url" class="link-secondary">{{ WEATHER_CREDIT.name }}</a>
          (<a :href="WEATHER_CREDIT.licenceUrl" class="link-secondary">{{ WEATHER_CREDIT.licenceName }}</a>).
        </template>
      </p>

      <SessionActionDialogs ref="dialogs" @changed="load" @deleted="router.push(weekRoute)" />
    </template>

    <template v-else-if="missing">
      <PageTitle title="Session Not Found" />
      <p class="text-center">This session does not exist. It may have been cancelled.</p>
      <div class="d-flex my-3 justify-content-center">
        <RouterLink :to="{ name: 'sessions' }">&laquo; Return to Sessions</RouterLink>
      </div>
    </template>
  </div>
</template>

<script setup lang="ts">
// One session's page, at a stable /sessions/<id> address that can be shared.
// Shows everything the sessions list does, with the same booking, waitlist,
// feedback and admin controls. Visitors who are not logged in can view it.
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import { useRoute, useRouter, type RouteLocationRaw } from 'vue-router'
import {
  ApiError, displayFullDate, displayRelativeDay, displayVenueTime, getSession, isFull, isSameDay, spacesLeft, startOfWeek, WEATHER_CREDIT, type Session
} from '@pfnext/shared'
import BookingCountPill from '@/components/BookingCountPill.vue'
import FreeSessionPill from '@/components/FreeSessionPill.vue'
import LocationName from '@/components/LocationName.vue'
import PageTitle from '@/components/PageTitle.vue'
import SessionActionDialogs from '@/components/SessionActionDialogs.vue'
import SessionControls from '@/components/SessionControls.vue'
import SessionRatings from '@/components/SessionRatings.vue'
import TrainerName from '@/components/TrainerName.vue'
import WeatherIndicator from '@/components/WeatherIndicator.vue'
import { SITE_NAME } from '@/app/site'
import { sanitizeHtml } from '@/app/sanitize'
import { useForecasts } from '@/composables/useForecasts'
import { isPastAt, useNow } from '@/composables/useNow'
import { absoluteUrl, loginRoute, sessionRoute } from '@/router'
import { user } from '@/stores/auth'
import { reportApiError } from '@/stores/apiError'

// How long the Share button says the link was copied
const COPIED_MILLIS = 2000

const route = useRoute()
const router = useRouter()
const now = useNow()

const sessionId = computed(() => Number(route.params.id))
const session = ref<Session | null>(null)
const missing = ref(false)
const dialogs = ref<InstanceType<typeof SessionActionDialogs> | null>(null)
const forecasts = useForecasts(computed(() => (session.value ? [session.value] : [])))

const past = computed(() => session.value !== null && isPastAt(session.value.datetime, now.value))
const booked = computed(() => Boolean(session.value?.booked) && !past.value)
// Whether the session falls in the current week, which the back link names
const thisWeek = computed(
  () => session.value !== null && isSameDay(startOfWeek(new Date(session.value.datetime)), startOfWeek(now.value))
)
const relativeDay = computed(() => (session.value ? displayRelativeDay(session.value.datetime, now.value) : null))
const endTime = computed(() =>
  session.value ? new Date(new Date(session.value.datetime).getTime() + session.value.duration_mins * 60000) : new Date()
)

const bookingSummary = computed(() => {
  const s = session.value!
  const booked = s.booking_count === 1 ? '1 member booked' : `${s.booking_count} members booked`
  if (past.value || s.max_booking_count === null) {
    return booked
  }
  if (isFull(s)) {
    return `${booked}, full`
  }
  const left = spacesLeft(s)!
  return `${booked}, ${left} ${left === 1 ? 'space' : 'spaces'} left`
})

// The sessions page, on the week (or day) of this session
const weekRoute = computed<RouteLocationRaw>(() =>
  session.value
    ? { name: 'sessions', query: { day: new Date(session.value.datetime).toLocaleDateString('sv') } }
    : { name: 'sessions' }
)

async function load() {
  const id = sessionId.value
  try {
    const result = await getSession(id)
    // Dropped if the page has moved on to another session meanwhile
    if (id === sessionId.value) {
      session.value = result
      missing.value = false
      document.title = `${result.session_type.name}, ${displayFullDate(result.datetime)} – ${SITE_NAME}`
    }
  } catch (error) {
    if (id !== sessionId.value) {
      return
    }
    session.value = null
    if (error instanceof ApiError && error.status === 404) {
      missing.value = true
    } else {
      reportApiError(error)
    }
  }
}

// Share: copies the session's address, the same whatever brought the member
// here, to the clipboard
const shareStatus = ref<'idle' | 'copied' | 'failed'>('idle')
let shareTimer: ReturnType<typeof setTimeout> | undefined

async function share() {
  clearTimeout(shareTimer)
  try {
    await navigator.clipboard.writeText(absoluteUrl(sessionRoute({ id: sessionId.value })))
    shareStatus.value = 'copied'
  } catch (error) {
    console.warn('Failed to copy the session link', error)
    shareStatus.value = 'failed'
  }
  shareTimer = setTimeout(() => (shareStatus.value = 'idle'), COPIED_MILLIS)
}
onBeforeUnmount(() => clearTimeout(shareTimer))

// The same component serves every session; logging in or out changes what
// the member sees of their booking
watch([sessionId, user], load, { immediate: true })
</script>
