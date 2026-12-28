<template>
  <!-- Delete confirmation -->
  <ConfirmModal ref="deleteModal" title="Delete Session" icon="bi-exclamation-triangle-fill" header-class="bg-danger" confirm-label="Delete" confirm-icon="bi-trash" confirm-class="btn-danger" @confirm="deleteSelected">
    <template v-if="deletingSession">
      <p>Are you sure you want to delete the following session?</p>
      <ul>
        <li>{{ displayFullDate(deletingSession.datetime) }} at {{ displayVenueTime(deletingSession.datetime) }}</li>
        <li>{{ deletingSession.session_type.name }}<span v-if="deletingSession.location">, {{ deletingSession.location.name }}</span></li>
        <li v-if="deletingSession.trainer">{{ deletingSession.trainer.name }}</li>
        <li>{{ deletingSession.booking_count }} member(s) booked</li>
      </ul>
      <p>This cannot be undone. All related bookings and attendance records will be deleted.</p>
      <p>Any credits that members spent on their bookings will be refunded to them.</p>
    </template>
  </ConfirmModal>

  <!-- Spend credits confirmation -->
  <ConfirmModal ref="creditsModal" title="Book with Credits" icon="bi-exclamation-triangle-fill" centered @confirm="confirmCredits">
    <template v-if="paymentConfirm">
      <p class="fs-5">Do you want to use {{ paymentConfirm.cost }} of your pay-as-you-go credits to book this session?</p>
      <p class="text-secondary">
        <i class="bi bi-info-circle"></i>&nbsp;<span v-if="paymentConfirm.cost === 1">This credit</span><span v-else>These credits</span> will be refunded if you cancel the booking before the session begins.
      </p>
    </template>
  </ConfirmModal>

  <!-- Joined waitlist -->
  <BsModal ref="waitlistModal" dialog-class="modal-dialog-centered">
    <div class="modal-header bg-warning text-bg-warning">
      <h5 class="modal-title"><i class="bi bi-hourglass-split"></i>&nbsp;Joined Waitlist</h5>
      <button type="button" class="btn-close text-bg-warning" data-bs-dismiss="modal" aria-label="Close"></button>
    </div>
    <div v-if="waitlistJoined" class="modal-body">
      <p class="text-center fs-5">You have joined the waiting list at position</p>
      <p class="text-center fs-1">{{ waitlistJoined.rank }}</p>
      <hr>
      <p class="text-secondary">If a space becomes available for you, it will be booked automatically and you will be notified by email.</p>
      <p v-if="waitlistJoined.cost > 0" class="text-secondary">
        <strong>NB:</strong> You must have a valid membership or sufficient Pay As You Go credits, otherwise the booking will fail and you will lose your waiting list place.
      </p>
    </div>
    <div class="modal-footer">
      <button type="button" class="btn btn-primary" data-bs-dismiss="modal">Got it!</button>
    </div>
  </BsModal>

  <!-- Session feedback -->
  <BsModal ref="feedbackModal" dialog-class="modal-dialog-centered">
    <div class="modal-header bg-primary">
      <h5 class="modal-title">Your Feedback</h5>
      <button type="button" class="btn-close" data-bs-dismiss="modal" aria-label="Close"></button>
    </div>
    <div class="modal-body">
      <p v-if="feedback.session">
        Please provide your feedback for {{ feedback.session.session_type.name }} session
        <span v-if="feedback.session.trainer">led by {{ feedback.session.trainer.name }}</span>
        on {{ displayFullDate(feedback.session.datetime) }} at {{ displayVenueTime(feedback.session.datetime) }}.
      </p>
      <form @submit.prevent="saveSessionFeedback">
        <label for="sessionRating" class="form-label">Rating:</label>
        <select id="sessionRating" v-model="feedback.rating" class="form-control">
          <option :value="5">★★★★★ 😁</option>
          <option :value="4">★★★★ 😀</option>
          <option :value="3">★★★ 😐</option>
          <option :value="2">★★ 🙁</option>
          <option :value="1">★ 😥</option>
        </select>
        <label for="sessionFeedbackComment" class="form-label">Comments:</label>
        <textarea id="sessionFeedbackComment" v-model="feedback.comment" class="form-control" rows="5"></textarea>
      </form>
      <div class="alert alert-secondary my-2">
        <i class="bi bi-info-circle"></i>&nbsp;Ratings and comments can be viewed anonymously by the session trainer and by admins. If you would like your name to be known, sign your comment.
      </div>
      <div v-if="feedback.error" class="alert alert-danger my-2"><i class="bi bi-exclamation-triangle-fill"></i> {{ feedback.error }}</div>
    </div>
    <div class="modal-footer">
      <button type="button" class="btn btn-secondary" data-bs-dismiss="modal">Close</button>
      <button type="button" class="btn btn-primary" @click="saveSessionFeedback">Save changes</button>
    </div>
  </BsModal>
</template>

<script setup lang="ts">
// The API calls and dialogs behind SessionControls' buttons, for any page
// that shows them: booking (asking first before spending credits),
// cancelling, the waitlist, feedback and deletion. Bind the exposed
// `handlers` to each SessionControls. Booking and cancelling update the
// session in place; after anything else the session needs reloading, which
// the `changed` event asks for (`deleted` after a deletion).
import { reactive, ref } from 'vue'
import {
  bookSession, cancelBooking, deleteSession, displayFullDate, displayVenueTime, joinWaitlist, leaveWaitlist, saveFeedback, type Session
} from '@pfnext/shared'
import BsModal from '@/components/BsModal.vue'
import ConfirmModal from '@/components/ConfirmModal.vue'
import { user } from '@/stores/auth'
import { tryApi } from '@/stores/apiError'

const emit = defineEmits<{
  changed: []
  deleted: [session: Session]
}>()

const deletingSession = ref<Session | null>(null)
const paymentConfirm = ref<{ session: Session; cost: number } | null>(null)
const waitlistJoined = ref<{ rank: number; cost: number } | null>(null)
const feedback = reactive<{ session: Session | null; rating: number | null; comment: string; error: string | null }>({
  session: null,
  rating: null,
  comment: '',
  error: null
})

const deleteModal = ref<InstanceType<typeof ConfirmModal> | null>(null)
const creditsModal = ref<InstanceType<typeof ConfirmModal> | null>(null)
const waitlistModal = ref<InstanceType<typeof BsModal> | null>(null)
const feedbackModal = ref<InstanceType<typeof BsModal> | null>(null)

async function book(session: Session, creditsUsed: number) {
  const result = await tryApi(() => bookSession(user.value!.id, session.id, creditsUsed, session.cost))
  if (!result) {
    return
  }
  if (result.outcome === 'credits_required') {
    paymentConfirm.value = { session, cost: result.cost }
    creditsModal.value?.show()
  } else {
    session.booking_count++
    session.booked = true
  }
}

function confirmCredits() {
  if (paymentConfirm.value) {
    void book(paymentConfirm.value.session, paymentConfirm.value.cost)
  }
}

async function cancel(session: Session) {
  const done = await tryApi(async () => {
    await cancelBooking(user.value!.id, session.id)
    return true
  })
  if (done) {
    session.booking_count--
    session.booked = false
  }
}

async function join(session: Session) {
  const entry = await tryApi(() => joinWaitlist(user.value!.id, session.id))
  if (entry) {
    waitlistJoined.value = { rank: entry.rank, cost: session.cost }
    waitlistModal.value?.show()
    emit('changed')
  }
}

async function leave(session: Session) {
  const done = await tryApi(async () => {
    await leaveWaitlist(user.value!.id, session.id)
    return true
  })
  if (done) {
    emit('changed')
  }
}

function confirmDelete(session: Session) {
  deletingSession.value = session
  deleteModal.value?.show()
}

async function deleteSelected() {
  const session = deletingSession.value
  if (!session) {
    return
  }
  const done = await tryApi(async () => {
    await deleteSession(session.id)
    return true
  })
  if (done) {
    emit('deleted', session)
  }
}

function openFeedback(session: Session) {
  feedback.session = session
  feedback.rating = session.rating
  feedback.comment = session.comment ?? ''
  feedback.error = null
  feedbackModal.value?.show()
}

async function saveSessionFeedback() {
  if (!feedback.session || feedback.rating === null) {
    feedback.error = 'Please choose a rating'
    return
  }
  try {
    await saveFeedback(feedback.session.id, user.value!.id, { rating: feedback.rating, comment: feedback.comment })
    feedbackModal.value?.hide()
    emit('changed')
  } catch (error) {
    feedback.error = error instanceof Error ? error.message : String(error)
  }
}

// Listeners for SessionControls' events
const handlers = {
  onBook: (session: Session) => book(session, 0),
  onCancel: cancel,
  onJoinWaitlist: join,
  onLeaveWaitlist: leave,
  onFeedback: openFeedback,
  onDelete: confirmDelete
}

defineExpose({ handlers })
</script>
