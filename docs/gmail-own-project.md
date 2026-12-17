# Gmail with your own Google project

Mailbox reads Gmail through a Google project of your own. It's free, just
for you, takes about 10 minutes, and you do it once. It gives Mailbox every
Gmail feature: mail, labels, filters and your automatic reply, the
calendar, contacts, and files you attach to events in Drive.

Use the Google account you want to read mail from. In Mailbox, choose
**Add Account**, then **Google**, then **Set up your own Google project**
and **Start**. Mailbox opens each Google Cloud page for you with **Open Google
Cloud** and says what to click; this page says the same, step by step. If
a step on Google's side looks different, Google has changed its pages:
look for the same words.

Already made a key? Choose **I Already Have a Key** and go to
[step 6](#step-6).

<a id="step-1"></a>

## Step 1: Make a project

Google keeps what Mailbox needs in a project of its own.
**Open Google Cloud** opens
[the new project page](https://console.cloud.google.com/projectcreate).

1. If Google asks you to agree to its terms first, choose your country and
   agree.
2. In **Project name**, type `Mailbox`.
3. Leave **Location** as it is and click **Create**.
4. Wait for the bell icon to say the project is ready.

<a id="step-2"></a>

## Step 2: Turn on Gmail, Calendar and Contacts

Mailbox reads your mail, calendar and contacts through these. **Open
Google Cloud** opens one page that turns on the Gmail, Google Calendar,
People and Google Drive APIs together.

1. Check that the project at the top says **Mailbox**. If not, click it and
   pick Mailbox.
2. Click **Next**, then **Enable**.

If that page fails, **Turn them on one at a time instead** opens each in
Google Cloud's library:
[Gmail API](https://console.cloud.google.com/apis/library/gmail.googleapis.com),
[Google Calendar API](https://console.cloud.google.com/apis/library/calendar-json.googleapis.com),
[People API](https://console.cloud.google.com/apis/library/people.googleapis.com) and
[Google Drive API](https://console.cloud.google.com/apis/library/drive.googleapis.com).
Click **Enable** on each.

<a id="step-3"></a>

## Step 3: Name the sign-in screen

Google shows this name when you sign in. **Open Google Cloud** opens
[Google Auth Platform](https://console.cloud.google.com/auth/overview).

1. Click **Get started**.
2. **App name**: `Mailbox`. **User support email**: your address.
3. **Audience**: choose **External**. (A work or school account with an
   organization may see **Internal**; that also works and needs no warning
   screen later. Pick it if offered.)
4. **Contact information**: your address again.
5. Tick the agreement and click **Create**.

<a id="step-4"></a>

## Step 4: Publish it

Publishing keeps you signed in. **Open Google Cloud** opens
[Audience](https://console.cloud.google.com/auth/audience).

1. Under **Publishing status**, click **Publish app**, then **Confirm**.
2. It should now say **In production**.

If you skip this, Google signs you out of Mailbox every 7 days. Chose
Internal? Then there's nothing to do here.

<a id="step-5"></a>

## Step 5: Make the key for Mailbox

The key lets Mailbox sign in through your project. **Open Google Cloud**
opens [a new client](https://console.cloud.google.com/auth/clients/create).

1. **Application type**: choose **Desktop app**.
2. **Name**: `Mailbox`, then **Create**.
3. On the next screen, click **Download JSON** before you close it.

Google shows this only once. If you closed it already, delete that key and
make a new one.

<a id="step-6"></a>

## Step 6: Give the file to Mailbox

Drop the file you downloaded where Mailbox asks for it, or click **Choose
File…** and pick it. **Copy and paste instead** takes the **Client ID**
and **Client secret** from the same Google Cloud page.

Then choose **Sign in with Google**. Google will say **"Google hasn't
verified this app"**. That's expected: the app is your own project, and
you're the only one using it. Click **Advanced**, then **Go to Mailbox
(unsafe)**. Then tick every box so every feature works. A box you leave
unticked turns off the feature that needs it, and Mailbox offers **Grant
Access** where you would use it.

## If something goes wrong

- **Google signs you out after 7 days, or asks again each week.** The
  project still says Testing: [publish it](#step-4).
- **Mailbox says Gmail, Calendar, Contacts or Drive is turned off in your
  project.** [Turn it on](#step-2), then sign in again.
- **Google doesn't recognize the key.** [Make a new key](#step-5) and
  download it again.
- **You did not allow Mailbox on Google's page.** Sign in again and allow
  it on Google's page this time.

## What Mailbox keeps

Mailbox keeps your project's key in your desktop's keyring, beside the
account's sign-in, and the next Google account you add can use the same
project: choose **Use your Google project again** instead of starting
again. A Gmail account you added through GNOME Online Accounts or an app
password gets its calendar and contacts through this project too: choose
**Grant Access** on the account, and Mailbox opens this setup where you
left it.

The [privacy policy](privacy-policy.md#what-mailbox-accesses-in-a-google-account)
says what each permission is for. To stop Mailbox's access, remove the
account in Mailbox, revoke it at https://myaccount.google.com/permissions,
or delete the project in Google Cloud.
