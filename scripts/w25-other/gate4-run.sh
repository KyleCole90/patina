#!/usr/bin/env bash
# Gate 4 gate-1 run for w25-other's mutation (gate4.patch in the LOG):
# the AB queue error, the Quizzes.Next contributing ids and the walk depth.
d=$(dirname "$0")
VARIANT=abnoworker "$d/run.sh" ab
VARIANT=osext "$d/run.sh" os
VARIANT=a11y "$d/run.sh" a11y
